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
}

// The cursor is a receipt for a particular event, not a device clock. A
// restore, history eviction or replacement can start a new retained window.
struct LiveTimeline {
    private(set) var run:LiveRun?
    private(set) var messages:[LiveMessage]=[]
    private(set) var stream:LivePage.Stream?
    private(set) var after:Int64=0
    private(set) var unavailable=false

    mutating func apply(_ page:LivePage,scope:String,initial:LiveRun)throws {
        let reset=page.reset==true
        guard page.runs.count<=1,page.events.count<=100,(!reset || page.stream != nil),
              Set(page.events.map(\.key)).count==page.events.count else {throw Issue.invalid}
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
            if page.stream != nil || fresh.stamp >= (run?.stamp ?? initial.stamp) {run=fresh}
            unavailable=false
        } else {
            guard page.events.isEmpty else {throw Issue.invalid}
            unavailable=true
            if reset {run=nil}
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

#if !ACTIVITY_REDUCER_TEST
import SwiftUI

private func feed(_ studio:Studio,_ scope:String,run:String,after:Int64,cursor:LivePage.Stream?) async throws -> LivePage {
    guard await studio.space?.scope==scope else { throw Issue.stale }
    var query:[String:Any]=["action":"live","run":run,"after":after]
    if let cursor { query["cursor"]=cursor.query }
    let row=try await studio.client().repository(scope:scope,query:query)
    return try JSONDecoder().decode(LivePage.self,from:JSONSerialization.data(withJSONObject:row))
}

struct RunningStrip:View {
    @EnvironmentObject var studio:Studio
    var showRows=true
    var body:some View {
        let runs=studio.runningDesktops
        let loaded=studio.liveDesktop != nil || studio.verifiedReviews != nil
        VStack(alignment:.leading,spacing:8) {
            if let limit=studio.limitMessage {
                Label(limit,systemImage:"icloud.slash").font(.footnote).foregroundStyle(.orange)
            }
            if !loaded {
                Label(studio.liveFailure ?? "Checking desktop runs…",systemImage:"desktopcomputer")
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
                                    let device=studio.devices.first{$0.id==progress.feed}
                                    let label=device?.name ?? "Desktop · "+String(progress.feed.prefix(4)).uppercased()
                                    Text(label+(studio.hasUpdate(for:progress) ? (progress.row.state=="checking merge" ? " · Checking merge":" · Running") : " · Last seen running"))
                                        .font(.caption).foregroundStyle(Color.quiet)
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

struct LiveRunView:View {
    @EnvironmentObject var studio:Studio
    @Environment(\.scenePhase) private var phase
    let initial:LiveRun
    private var nodes:[LiveNode] {
        let saved=checkpoint?.workflow
        if let actual=run, let list=actual.nodes, !list.isEmpty,actual.stamp >= (saved?.updated ?? 0) {return list}
        if let saved,!saved.tasks.isEmpty {return saved.tasks.map{LiveNode(id:$0.id,title:$0.title,role:$0.role,status:$0.status,deps:$0.deps ?? [],summary:$0.summary)}}
        return run?.nodes ?? initial.nodes ?? []
    }
    private var displayed:[LiveMessage] {timeline.messages.filter{selected==nil || $0.task==selected}}
    private var checkpoint:(feed:String,workflow:DesktopActivity.Run)? {
        guard initial.source.hasPrefix("mac-") else{return nil}
        let feed=String(initial.source.dropFirst(4))
        guard let saved=studio.verifiedReviews?.desktop.first(where:{$0.feed==feed})?.items.first(where:{initial.source+"/"+$0.id==initial.id}) else{return nil}
        return (feed,saved)
    }
    @State private var timeline=LiveTimeline()
    private var run:LiveRun? {timeline.run}
    @State private var selected:String?
    @State private var mode=UserDefaults.standard.object(forKey:PhoneView.graph) as? Bool == false ? 1:0
    @State private var note:String?
    @State private var showingTimeline=false
    @State private var showingActions=false
    private var node:LiveNode? { nodes.first{$0.id==selected} }
    private var current:LiveRun {run ?? initial}
    private var completed:Int {nodes.filter{["done","passed","completed"].contains($0.status)}.count}
    @EnvironmentObject private var account:AccountCloud
    private var sourceName:String {
        guard initial.source.hasPrefix("mac-") else{return studio.originName(initial.source)}
        let feed=checkpoint?.feed ?? String(initial.source.dropFirst(4))
        return AccountRunner.displayName(account.onlineRunners,project:studio.profile?.projectID ?? "",
                                         feed:feed,fallback:studio.shortDeviceName(feed))
    }
    var body:some View {
        List {
            VStack(alignment:.leading,spacing:8) {
                Text(current.title).font(.largeTitle.bold()).textSelection(.enabled)
                let detail=nodes.isEmpty ? current.state.capitalized : "\(completed) of \(nodes.count) complete"
                Label(sourceName+" · "+detail,systemImage:initial.source=="cloud" ? "icloud":"desktopcomputer").foregroundStyle(Color.quiet)
                if !current.active && !nodes.isEmpty && !(mode==2 && checkpoint?.workflow.showsMergeChecks==true) {Text(current.state.replacingOccurrences(of:"-",with:" ").capitalized).font(.subheadline.weight(.semibold))}
                EditorStrip(labels:["Tasks","Activity","Changes"],index:$mode)
            }.listRowSeparator(.hidden)
            if let note {Label(note,systemImage:"clock").foregroundStyle(Color.caution)}
            if mode==0 {tasks} else if mode==1 {activity} else {changes}
        }.listStyle(.plain).navigationBarTitleDisplayMode(.inline)
        .navigationDestination(isPresented:$showingActions) {
            if let saved=checkpoint,let scope=studio.space?.scope {
                DesktopRunDetails(initial:saved.workflow,feedID:saved.feed,scope:scope)
            } else {ContentUnavailableView("Run unavailable",systemImage:"clock")}
        }
        .toolbar {
            ToolbarItem(placement:.principal){ProjectSwitcherLabel(compact:true)}
            ToolbarItemGroup(placement:.topBarTrailing){
                if checkpoint != nil {
                    Button("Actions"){showingActions=true}.accessibilityLabel("Run details and actions")
                } else {ProjectMenu()}
            }
        }
        .safeAreaInset(edge:.bottom) {
            if mode==1,!timeline.unavailable,let saved=checkpoint,let node,node.status=="running" {
                TaskMessageComposer(feed:saved.feed,run:saved.workflow,node:node)
                    .id(initial.id+"/"+node.id)
            }
        }
        .scrollDismissesKeyboard(.interactively)
        .scrollContentBackground(.hidden).background(Color.ink)
        .onAppear {if selected==nil && mode==0 {selected=nodes.first{$0.status=="running"}?.id}}
        .workInspector()
        .onChange(of:run?.nodes?.map(\.id)) {_,ids in
            if let selected,ids?.contains(selected) != true { self.selected=nil }
        }
        .task(id:(studio.space?.scope ?? "")+initial.id+String(phase == .active)){
            guard let scope=studio.space?.scope,phase == .active else{return}
            repeat{
                var full=false
                do {
                    let page=try await feed(studio,scope,run:initial.id,after:timeline.after,cursor:timeline.stream)
                    try Task.checkCancellation()
                    guard studio.space?.scope==scope else{return}
                    try timeline.apply(page,scope:scope,initial:initial)
                    full=page.events.count==100
                    note=timeline.unavailable ? "No current activity record for this run.":nil
                } catch { if !Task.isCancelled{note=error.localizedDescription} }
                if !full {try? await Task.sleep(for:.seconds(note==nil ? 3:10))}
            }while !Task.isCancelled
        }
    }
    @ViewBuilder private var tasks:some View {
        if nodes.isEmpty {
            ContentUnavailableView("No tasks recorded yet",systemImage:"point.3.connected.trianglepath.dotted",description:Text("Check Activity for planning updates."))
        } else {
            TaskGraph(nodes:nodes,selection:$selected).listRowInsets(EdgeInsets(top:4,leading:12,bottom:4,trailing:12))
            if let node {
                VStack(alignment:.leading,spacing:9) {
                    HStack {
                        Image(systemName:node.status=="done" ? "checkmark.circle":"circle.dotted").foregroundStyle(Color.linkBlue).font(.title2)
                        VStack(alignment:.leading,spacing:3) {Text(node.title).font(.headline);Text(node.role+" · "+node.status.capitalized).foregroundStyle(Color.quiet).font(.subheadline)}
                    }
                    let next=nodes.filter{$0.deps.contains(node.id)}.map(\.title)
                    if !next.isEmpty {Text("Needed by "+next.joined(separator:", ")).font(.callout)}
                    Button {mode=1} label:{HStack{Text("View activity");Spacer();Image(systemName:"arrow.right")}}.buttonStyle(EditorButton())
                }.padding(.vertical,5)
                DisclosureGroup("Task details") {
                    if !node.deps.isEmpty {Text("Depends on "+node.deps.map{id in nodes.first{$0.id==id}?.title ?? id}.joined(separator:", "))}
                    if let saved=checkpoint,let step=saved.workflow.tasks.first(where:{$0.id==node.id}) {
                        if let brief=step.brief,!brief.isEmpty {Text(brief).textSelection(.enabled)}
                        Text("Attempts \(step.attempts) · Retries \(step.retries)").font(.caption)
                        DesktopWorkflowControl(run:saved.workflow,feed:saved.feed,task:step)
                    }
                    if let text=node.summary,!text.isEmpty {TaskReport(node:node)}
                    else {Text("No result recorded yet.").foregroundStyle(.secondary)}
                }
            }
            DisclosureGroup("All tasks (\(nodes.count))") {
                ForEach(nodes){item in
                    Button {selected=item.id;mode=1} label:{
                        VStack(alignment:.leading) {Text(item.title).font(.headline);Text(item.role+" · "+item.status).font(.subheadline).foregroundStyle(Color.quiet)}
                    }
                }
            }
        }
        if let saved=checkpoint,let plan=saved.workflow.plan,let scope=studio.space?.scope {
            NavigationLink {PlanInspector(run:saved.workflow,plan:plan,feed:saved.feed,scope:scope)} label:{Label("Review plan",systemImage:"list.number")}
        }
        if checkpoint?.workflow.showsMergeChecks==true {
            Button("View merge review"){mode=2}.buttonStyle(EditorButton(primary:true))
        }
    }
    @ViewBuilder private var activity:some View {
        HStack {
            Menu {
                Button("All tasks"){selected=nil}
                ForEach(nodes){item in Button(item.title+" · "+item.role){selected=item.id}}
            } label:{Label(node?.title ?? "All tasks",systemImage:"line.3.horizontal.decrease").frame(minHeight:44)}
            Spacer()
            Button(showingTimeline ? "Conversation":"Timeline"){showingTimeline.toggle()}.frame(minHeight:44)
        }.buttonStyle(.borderless)
        if displayed.isEmpty {
            Text(selected==nil ? (current.active ? "Waiting for the next update…":"No messages recorded for this run.") : "No messages recorded for this task.").foregroundStyle(Color.quiet)
            ForEach(nodes.filter{($0.id==selected || selected==nil) && !($0.summary ?? "").isEmpty}) {item in
                VStack(alignment:.leading) {Text(item.title).font(.headline);TaskReport(node:item)}
            }
        }
        ForEach(displayed.sorted{$0.stamp==$1.stamp ? $0.seq<$1.seq:$0.stamp<$1.stamp}){item in
            LiveEventRow(item:item,timeline:showingTimeline){mode=2}
        }
        if selected==nil && nodes.contains(where:{$0.status=="running"}) {
            Menu("Message an agent") {ForEach(nodes.filter{$0.status=="running"}){item in Button(item.role+" · "+item.title){selected=item.id}}}
        }
    }
    @ViewBuilder private var changes:some View {
        if let saved=checkpoint,let scope=studio.space?.scope {
            if saved.workflow.showsMergeChecks {WorkflowMergeChecks(run:saved.workflow,feed:saved.feed,scope:scope,embedded:true)}
            else {
                let touched=timeline.messages.filter{$0.kind=="file-change"}
                if touched.isEmpty {Text("No file changes reported yet.").foregroundStyle(Color.quiet)}
                ForEach(touched){item in Label(item.title,systemImage:"doc.text").textSelection(.enabled)}
                ForEach(saved.workflow.tasks){task in
                    if !(task.history ?? []).isEmpty {DesktopTaskSummary(run:saved.workflow,feed:saved.feed,task:task,current:true)}
                }
            }
        }
        if let scope=studio.space?.scope {
            NavigationLink {RepositoryPanel(scope:scope,initialView:"compare")} label:{Label("Compare project branches",systemImage:"arrow.triangle.branch")}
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

struct StoredTaskGraph: View {
    let nodes: [LiveNode]
    @State private var selection: String?
    var body: some View {
        Section("Task graph") {
            TaskGraph(nodes: nodes, selection: $selection).listRowInsets(EdgeInsets())
            if let node = nodes.first(where: { $0.id == selection }) {
                Text(node.title).font(.headline)
                Text(node.role + " · " + node.status).font(.caption)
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
                Text(node.title).font(.subheadline.weight(.semibold)).multilineTextAlignment(.center).lineLimit(2)
                StageLabel(title:node.status.replacingOccurrences(of:"_",with:" ").capitalized,tone:color(node.status))
                    .lineLimit(1).minimumScaleFactor(0.7)
            }.padding(.horizontal,4).frame(width:width,height:height)
                .background(active ? Color.blueAction.opacity(0.09):Color.panel,in:RoundedRectangle(cornerRadius:8))
                .overlay(RoundedRectangle(cornerRadius:8).stroke(active ? Color.linkBlue:Color.quiet.opacity(0.5),lineWidth:active ? 2:1))
                .contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityLabel(node.title+", "+node.role+", "+node.status)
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
