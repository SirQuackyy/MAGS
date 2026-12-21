import AVKit
import SwiftUI
import Charts
import ImageIO
import UniformTypeIdentifiers
import UIKit

struct BacklogView:View {
    @EnvironmentObject private var studio:Studio
    @State private var backlog = SharedBacklog()
    @State private var checkpoint: Pointer?
    @State private var newItem = ""
    @State private var removing: SharedBacklog.Item?
    @State private var priority = 3
    @State private var working = false
    @State private var message: String?
    private var current: Bool { checkpoint != nil && checkpoint == studio.space?.head }
    var body:some View {
        List {
            if let message {Text(message).font(.callout).textSelection(.enabled)}
            else if !current {ProgressView("Loading backlog…")}
            backlogRows
        }.scrollContentBackground(.hidden).background(Color.ink)
        .navigationTitle("Backlog").navigationBarTitleDisplayMode(.inline)
        .confirmationDialog("Remove this item from the shared backlog?",isPresented:Binding(get:{removing != nil},set:{if !$0 {removing=nil}}),presenting:removing) { item in
            Button("Remove from backlog",role:.destructive) { Task { await edit(item,retry:false) } }
        } message: { item in Text(item.prompt) }
        .refreshable { await studio.sync(); await load() }
        .task(id:(studio.space?.scope ?? "")+(studio.space?.head.digest ?? "")) { await load() }
    }

    @ViewBuilder private var backlogRows:some View {
        Section("Up next") {
            ForEach(backlog.items) { item in
                VStack(alignment:.leading,spacing:8) {
                    Text(item.jobSummary ?? item.prompt).textSelection(.enabled)
                    if item.needsDesktop && item.status=="queued" {
                        Label("Waiting in the Mac’s Studio backlog",systemImage:"desktopcomputer").font(.caption).foregroundStyle(.secondary)
                    }
                    if let labels=item.labels,!labels.isEmpty {
                        Text(labels.joined(separator:" · ")).font(.caption).foregroundStyle(.secondary)
                    }
                    HStack {
                        Text("Priority \(item.priority) · \(item.status)").font(.caption).foregroundStyle(.secondary)
                        Spacer()
                        if item.canRemove {
                            Menu {
                                if item.status=="queued" {
                                    if !item.needsDesktop { Button("Plan feature") { Task { await plan(item) } } }
                                    Button("Move up") { Task { await move(item, by:-1) } }
                                    Button("Move down") { Task { await move(item, by:1) } }
                                }
                                if item.canRetry { Button("Retry at end of backlog") { Task { await edit(item,retry:true) } } }
                                Button("Remove from backlog",role:.destructive) { removing=item }
                            } label: { Image(systemName:"ellipsis.circle").accessibilityLabel("Actions for \(item.prompt)") }
                        }
                    }
                }
            }
            TextField("Add a feature or task",text:$newItem,axis:.vertical).lineLimit(2...6)
            Stepper("Priority \(priority)",value:$priority,in:1...5)
            Button("Add to backlog") { Task { await add() } }.disabled(newItem.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
        }.disabled(!current || working)
    }
    private func load() async {
        guard let base = studio.space else { checkpoint=nil; return }
        do {
            let items=try await studio.client().sharedBacklog(in:base)
            try Task.checkCancellation()
            guard studio.space?.scope == base.scope, studio.space?.head == base.head else { return }
            backlog=items; checkpoint=base.head; message=nil
        } catch is CancellationError { }
        catch { if !Task.isCancelled { message=error.localizedDescription; checkpoint=nil } }
    }
    private func save(_ next: SharedBacklog) async {
        guard !working, current, let base=studio.space else { return }
        working=true
        defer { working=false }
        do {
            _ = try await studio.write(in:base) { api in try await api.saveBacklog(next,in:base) }
            message=nil
            await load()
        } catch { message=error.localizedDescription }
    }
    private func add() async {
        let text=newItem.trimmingCharacters(in:.whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        let id=UUID().uuidString.lowercased()
        var next=backlog
        next.items.append(.init(id:id,prompt:text,priority:priority,status:"queued"))
        await save(next)
        if backlog.items.contains(where:{$0.id==id}) { newItem="" }
    }
    private func move(_ item:SharedBacklog.Item, by delta:Int) async {
        let queued=backlog.items.indices.filter { backlog.items[$0].status=="queued" }
        guard let from=queued.firstIndex(where:{backlog.items[$0].id==item.id}),queued.indices.contains(from+delta) else { return }
        var next=backlog
        next.items.swapAt(queued[from],queued[from+delta]); await save(next)
    }
    private func edit(_ item:SharedBacklog.Item,retry:Bool) async {
        do {
            var next=backlog
            if retry { try next.retry(item) } else { try next.remove(item) }
            await save(next)
        } catch { message=error.localizedDescription }
    }
    private func plan(_ item:SharedBacklog.Item) async {
        guard current,!working,let base=studio.space,let p=studio.profile else { return }
        working=true
        defer { working=false }
        do {
            let input="plan backlog "+item.id
            let draft=try ProjectTool(role:"studio",tool:"codex").draft(input:input,space:base,commit:p.commit)
            try await studio.submitTask(draft)
            message="Planning request queued. Follow it in Jobs & artifacts."
        } catch { message=error.localizedDescription }
    }
}

struct DesktopRunDetails:View {
    @EnvironmentObject private var studio:Studio
    let initial:DesktopActivity.Run
    let feedID,scope:String
    @State private var desktopRetry:String?
    @State private var working=false
    @State private var message:String?
    private var current:Bool { studio.space?.scope==scope && studio.verifiedReviews != nil }
    private func progress(_ run:DesktopActivity.Run) -> String {
        if run.gate == "planning-failed" { return "No tasks started" }
        if run.tasks.isEmpty { return "Blueprint" }
        return "\(run.tasks.filter { $0.status == "done" }.count) of \(run.tasks.count) tasks done"
    }
    var body:some View {
        if let feed=studio.verifiedReviews?.desktop.first(where:{$0.feed==feedID}),studio.space?.scope==scope {
            content(feed:feed)
        } else {
            ContentUnavailableView("Run unavailable",systemImage:"clock",description:Text("Reconnect to the original project to refresh this run."))
        }
    }
    private func content(feed:DesktopActivity) -> some View {
        let latest=feed.items.first(where:{$0.id==initial.id})
        let run=latest ?? initial
        let key=feed.id+"/"+run.id
        let showRetry=Binding<Bool>(get:{desktopRetry==key},set:{if !$0 {desktopRetry=nil}})
        return List {
            VStack(alignment:.leading,spacing:6) {
                Text(run.displayTitle).font(.title2.bold())
                Label(studio.shortDeviceName(feed.id)+" · "+run.stateLabel,systemImage:"desktopcomputer")
                    .font(.subheadline).foregroundStyle(Color.quiet)
                Text(progress(run)).font(.subheadline)
            }.padding(.vertical,4)
            if latest == nil || !studio.onlineFeeds.contains(feed.id) {
                Label("Last synced status. Reconnect this desktop for live updates.",systemImage:"clock")
            }
            if latest != nil {
                Section("Run controls") { DesktopWorkflowControl(run:run,feed:feed.id,task:nil) }
            }
            if let reason=run.queueExplanation {
                Label(reason,systemImage:"clock.arrow.circlepath").font(.callout)
            }
            if studio.delayedHistory.contains(feed.id) {
                Label("Recent activity is available. Earlier events are still syncing.",systemImage:"clock.arrow.circlepath").font(.caption)
            }
            if let info=run.activity,info.v==2,let stamp=info.observed,stamp>0,stamp<32503680000000 {
                HStack {Text("Last change"); Text(Date(timeIntervalSince1970:Double(stamp)/1000),style:.relative)}
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let info=run.activity,info.v==2,info.affected>0,info.affected<=10000,info.releases>=0,info.releases<=info.affected {
                Label("\(info.affected) waiting on this run · \(info.releases) with no other known dependency",systemImage:"point.3.connected.trianglepath.dotted").font(.caption)
                if let n=info.downstream,n>info.affected,n<=10000 {Text("\(n) across the full dependency chain").font(.caption)}
            }
            if (feed.pageHashes?.count ?? 0) > (studio.historyDepth[feed.id] ?? 2) {
                Button("Load earlier activity") { studio.moreHistory(feed.id) }
            }
            if let rows=studio.histories[feed.id]?[run.id] ?? run.transitions,!rows.isEmpty {
                DisclosureGroup("Activity (\(rows.count))") {
                    ForEach(rows,id:\.seq) { entry in
                        HStack(alignment:.firstTextBaseline) {
                            VStack(alignment:.leading,spacing:3) {
                                Text(entry.state.replacingOccurrences(of:"-",with:" ").capitalized).font(.callout.weight(.medium))
                                Text(entry.task ?? entry.kind.capitalized).font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Text(Date(timeIntervalSince1970:Double(entry.at)/1000),style:.relative).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
            }
            if run.gate == "planning-failed" || run.retryingPlan == true {
                Section(run.gate == "planning-failed" ? "Why planning stopped" : "Previous planning issue") {
                    Text(run.planningFailure ?? "The planner could not publish a verified blueprint. Check the desktop backlog for the failed step.")
                        .textSelection(.enabled)
                    if run.retryingPlan == true {
                        Label("Retrying this plan. The same run will continue.",systemImage:"arrow.clockwise")
                    } else {
                        Text("Autopilot retries temporary resource failures when capacity returns. For a required decision, review the backlog on the paired desktop.")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
            if let count=run.unconfirmedRequests, count>0 {
                Section("Provider requests") {
                    Label("Waiting for confirmation (\(count))",systemImage:"clock.badge.exclamationmark")
                        .foregroundStyle(.orange)
                    Text("Check the provider’s history before requesting more output. Cancelling the run may leave a charge.")
                        .font(.footnote).foregroundStyle(.secondary)
                }
            }
            if run.allDone, run.mergeState == "merged", let commit=run.mergeCommit {
                Text("Merge commit " + String(commit.prefix(10))).font(.system(.caption,design:.monospaced))
            }
            if run.gate=="awaiting-approval" && run.plan==nil {
                Label(run.reviewExplanation,systemImage:"arrow.triangle.2.circlepath")
            }
            FailureReport(nodes:run.tasks.map { LiveNode(id:$0.id,title:$0.title,role:$0.role,status:$0.status,deps:$0.deps ?? [],summary:$0.summary) }, retryable:run.canRetry)
            if latest != nil && run.canRetry {
                Button("Review and retry on desktop") { desktopRetry=key }
                    .disabled(working || !current)
                    .confirmationDialog("Queue this retry for the paired desktop?",isPresented:showRetry,titleVisibility:.visible) {
                        Button("Approve retry of unfinished tasks") { Task { await retryDesktop(run,feed:feed.id) } }
                    }
            }
            if let message { Text(message).font(.callout) }
            if !run.tasks.isEmpty && !run.showsMergeChecks {
                Section("Task records") {
                    ForEach(run.tasks) { task in
                        DesktopTaskSummary(run:run,feed:feed.id,task:task,current:latest != nil)
                    }
                }
            }
            Section {
                WorkflowFilm(idea:run.id,feed:feed.id).id(key+"/"+scope)
            } footer:{
                Text("Updated " + Date(timeIntervalSince1970:Double(run.updated)/1000).formatted())
            }
        }.navigationTitle("Run actions").navigationBarTitleDisplayMode(.inline)
            .workInspector()
    }
    private func retryDesktop(_ run:DesktopActivity.Run,feed:String) async {
        guard current,!working,let base=studio.space,base.scope==scope else { return }
        working=true
        message="Sending retry to the paired desktop…"
        defer { working=false }
        do {
            let api=try await studio.client()
            guard studio.space?.scope==base.scope && studio.space?.head==base.head else { throw Issue.stale }
            let state=try await api.retryDesktop(run,feed:feed,in:base)
            message=state=="queued" ? "Retry queued for the paired desktop. It will run when Studio is connected." : "Desktop retry started."
        } catch { message=error.localizedDescription }
    }
}

struct WorkflowBoard: View {
    enum Filter:String,CaseIterable { case all="All",review="Review",failed="Failed",active="Active",history="History",backlog="Backlog" }
    @State private var filter:Filter
    @State private var boardVisible=false
    @State private var desktopRetry:String?
    init(initial:Filter = .all) { _filter=State(initialValue:initial) }
    @EnvironmentObject private var editor:EditorSession
    private let tabs:[Filter]=[.all,.active,.review,.failed,.history]
    private var shownFlows:[WorkspaceWorkflow] {
        flows.filter { row in
            let gate=row.value.gate
            let archived=["applied","discarded","rejected","cancelled","done","completed"].contains(gate)
            switch filter {
            case .all:return true
            case .active:return !archived && !row.value.needsReview && gate != "failed"
            case .history:return archived
            case .review:return row.value.needsReview
            case .failed:return gate=="failed"
            case .backlog:return false
            }
        }
    }
    @State private var search=""
    private var desktopByID:[String:(DesktopActivity,DesktopActivity.Run)] {
        var rows=[String:(DesktopActivity,DesktopActivity.Run)]()
        for source in desktop {
            let prefix=WorkflowSource.key(for:source.feed)+"/"
            for row in source.items {rows[prefix+row.id]=(source,row)}
        }
        return rows
    }
    private var matches:[DesktopProgress] {
        let byID=desktopByID
        let query=search.trimmingCharacters(in:.whitespacesAndNewlines)
        return studio.desktopProgress.filter { item in
            let saved=byID[item.id]?.1
            if !query.isEmpty && !item.row.title.localizedCaseInsensitiveContains(query) &&
                !studio.desktopName(item.feed).localizedCaseInsensitiveContains(query) {return false}
            let state=item.row.state.lowercased().replacingOccurrences(of:"-",with:" ")
            // A just-resumed run may still have a failure in its older file
            // checkpoint. Surface the current run in Active immediately.
            if item.running { return filter == .all || filter == .active }
            let failed=saved?.failed==true || saved?.mergeBlocked==true || ["failed","planning failed","merge blocked"].contains(state)
            let review=saved?.gate=="awaiting-approval" || saved?.mergeBlocked==true || ["awaiting approval","merge blocked","ready to merge","review"].contains(state)
            let archived=["cancelled","discarded","rejected","merged","done","completed","applied"].contains(state) ||
                (saved?.allDone==true && !review && !failed && !item.running)
            switch filter {
            case .all:return true
            case .review:return review
            case .failed:return failed
            case .active:return !archived && !failed && !review
            case .history:return archived
            case .backlog:return false
            }
        }
    }
    private var shownJobs:[Job] {
        switch filter {
        case .review:return studio.ready
        case .active:return studio.jobs.filter{["running","queued"].contains($0.state)}
        case .failed:return studio.jobs.filter { $0.needsAttention }
        default:return []
        }
    }
    @EnvironmentObject var studio: Studio
    private var flows:[WorkspaceWorkflow] { studio.verifiedReviews?.cloud ?? [] }
    private var desktop:[DesktopActivity] { studio.verifiedReviews?.desktop ?? [] }
    @State private var backlog = SharedBacklog()
    @State private var checkpoint: Pointer?
    @State private var newItem = ""
    @State private var removing: SharedBacklog.Item?
    @State private var priority = 3
    @State private var working = false
    @State private var message: String?
    private var current: Bool { filter == .backlog ? checkpoint != nil && checkpoint == studio.space?.head : studio.verifiedReviews != nil }
    private var showEmptyState:Bool {
        if filter == .history && !studio.earlierDesktopHistory.isEmpty {return false}
        guard current,filter != .all,filter != .backlog,shownFlows.isEmpty,shownJobs.isEmpty,
              matches.isEmpty,search.isEmpty,let count=studio.confirmedDesktopCount,studio.liveIndex?.next==nil else{return false}
        if filter == .active && count != 0 {return false}
        return filter != .review || !studio.devices.contains(where:{$0.pendingReviews>0})
    }

    var body: some View {
        List {
            if let message { Text(message).font(.callout).textSelection(.enabled) }
            if !current {
                if let failure=studio.reviewError,filter != .backlog {
                    Label(failure,systemImage:"exclamationmark.icloud").foregroundStyle(.orange)
                } else {ProgressView("Syncing workflows…")}
            }
            if filter != .backlog {
                EditorStrip(labels:tabs.map(\.rawValue),index:Binding(get:{tabs.firstIndex(of:filter) ?? 0},set:{filter=tabs[$0]}))
                    .listRowInsets(EdgeInsets()).listRowBackground(Color.chrome)
                if filter == .all || filter == .active {
                    RunningStrip(showRows:false)
                    if studio.devices.contains(where:{$0.sourceValid && !($0.pickups ?? []).isEmpty}){
                        NavigationLink {InterruptedTasks(source:nil)} label:{Label("Recover interrupted tasks",systemImage:"icloud.and.arrow.up")}
                    }
                }
                if filter == .all || filter == .failed || filter == .active {
                    JobRecoveryLink()
                }
                if filter == .review && studio.devices.contains(where:{$0.pendingReviews>0}) {DesktopControlSection(reviewsOnly:true)}
            }
            if filter != .all && !shownJobs.isEmpty {
                Section("Cloud jobs") {
                    ForEach(shownJobs) { job in
                        NavigationLink { Detail(id:job.id) } label: {
                            VStack(alignment:.leading,spacing:4) {
                                ServiceJobTitle(job:job)
                                if job.recovery?.pending==true {
                                    Label("Review saved worker files",systemImage:"arrow.triangle.branch").font(.subheadline).foregroundStyle(Color.signal)
                                } else if let reason=job.guidance { Text(reason).font(.caption).foregroundStyle(.secondary).lineLimit(2) }
                                Text(job.statusLabel).font(.caption.weight(.medium)).foregroundStyle(Color.quiet)
                            }
                        }
                    }
                }
            }
            if showEmptyState {
                ContentUnavailableView(filter == .review ? "No pending decisions" : filter == .active ? "No active workflows" : filter == .history ? "No finished workflows" : "No failed runs",
                    systemImage:filter == .review ? "checkmark.circle" : "checkmark.seal",
                    description:Text("Pull down to refresh this project."))
            }
            desktopList
            if filter != .backlog,let page=studio.liveIndex {
                // Keep the last report reachable without attaching its controls
                // while a replacement device or an unknown source is syncing.
                let sources=studio.workflowSources
                if page.next != nil || page.runs.contains(where:{sources.visibility($0) != .current}) {
                    NavigationLink {LiveWorkflows()} label:{Label("Browse full workflow history",systemImage:"clock.arrow.circlepath")}
                }
            }
            if !shownFlows.isEmpty { Section("Cloud workflows") {
                ForEach(shownFlows) { flow in
                    NavigationLink {
                        WorkflowDetail(flow: flow)
                    } label: {
                        HStack(spacing:12) {
                            if let base=studio.space, let entry=flow.cover(in:base) {
                                ProjectThumbnail(entry:entry,base:base).frame(width:64,height:54).clipShape(RoundedRectangle(cornerRadius:7))
                            }
                            VStack(alignment:.leading,spacing:5) {
                                Text(flow.value.blueprint.title).font(.headline)
                                StageLabel(title:flow.value.stateLabel,tone:flow.value.gate=="failed" ? .red : flow.value.needsReview ? .orange:.linkBlue)
                            }
                        }.padding(.vertical,6)
                    }
                }
            } }
            if filter == .all && !studio.jobs.isEmpty {
                Section("Recent jobs") {
                    ForEach(studio.jobs.prefix(4)) { job in
                        NavigationLink {Detail(id:job.id)} label:{JobLine(job:job)}
                    }
                }.listRowBackground(Color.panel)
            }
            if filter == .all {
                Section {
                    NavigationLink {List{ DesktopControlSection(reviewsOnly:false) }.navigationTitle("Devices")} label:{DesktopStatusLine()}
                }
            }
            if filter == .backlog { Section("Up next") {
                ForEach(backlog.items) { item in
                    VStack(alignment:.leading,spacing:8) {
                        Text(item.jobSummary ?? item.prompt).textSelection(.enabled)
                        if item.needsDesktop && item.status=="queued" {
                            Label("Waiting in the desktop backlog",systemImage:"desktopcomputer").font(.caption).foregroundStyle(.secondary)
                        }
                        if let labels=item.labels,!labels.isEmpty {
                            Text(labels.joined(separator:" · ")).font(.caption).foregroundStyle(.secondary)
                        }
                        HStack {
                            Text("Priority \(item.priority) · \(item.status)").font(.caption).foregroundStyle(.secondary)
                            Spacer()
                            if item.canRemove {
                                Menu {
                                    if item.status=="queued" {
                                        if !item.needsDesktop { Button("Plan feature") { Task { await plan(item) } } }
                                        Button("Move up") { Task { await move(item, by:-1) } }
                                        Button("Move down") { Task { await move(item, by:1) } }
                                    }
                                    if item.canRetry { Button("Retry at end of backlog") { Task { await edit(item,retry:true) } } }
                                    Button("Remove from backlog",role:.destructive) { removing=item }
                                } label: { Image(systemName:"ellipsis.circle").accessibilityLabel("Actions for \(item.prompt)") }
                            }
                        }
                    }
                }
                TextField("Add a feature or task",text:$newItem,axis:.vertical).lineLimit(2...6)
                Stepper("Priority \(priority)",value:$priority,in:1...5)
                Button("Add to backlog") { Task { await add() } }.disabled(newItem.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
            }.disabled(!current || working) }
        }
        .scrollContentBackground(.hidden).background(Color.ink)
        .navigationTitle(filter == .backlog ? "Backlog" : "Workflows")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if filter != .backlog {
                ToolbarItem(placement:.topBarTrailing) {
                    Menu {
                        NavigationLink {LiveWorkflows()}label:{Label("Live agent output",systemImage:"waveform")}
                        NavigationLink {ServiceActivity()}label:{Label("Recent activity",systemImage:"clock.arrow.circlepath")}
                        NavigationLink {Board()}label:{Label("All jobs",systemImage:"list.bullet")}
                        NavigationLink {ProjectReports()}label:{Label("Project reports",systemImage:"chart.bar.doc.horizontal")}
                    }label:{Image(systemName:"ellipsis.circle").accessibilityLabel("Workflow tools")}
                }
            }
        }
        .safeAreaInset(edge:.bottom,spacing:0) {
            if filter != .backlog {
                HStack {
                    NavigationLink {WorkflowBoard(initial:.backlog)} label:{Label("Backlog",systemImage:"list.bullet")}.buttonStyle(EditorButton())
                    Button { editor.compose(plan:true) } label:{Label("New workflow",systemImage:"plus")}.buttonStyle(EditorButton(primary:true)).disabled(editor.sending)
                }.padding(12).background(Color.chrome)
            }
        }
        .confirmationDialog("Remove this item from the shared backlog?",isPresented:Binding(get:{removing != nil},set:{if !$0 {removing=nil}}),presenting:removing) { item in
            Button("Remove from backlog",role:.destructive) { Task { await edit(item,retry:false) } }
        } message: { item in Text(item.prompt) }
        .onAppear {boardVisible=true;studio.interruptBoardTiming()}
        .onDisappear {boardVisible=false;studio.interruptBoardTiming()}
        .onChange(of:filter) {_,_ in studio.interruptBoardTiming()}
        .onChange(of:studio.liveIndex?.revision) {_,revision in
            guard boardVisible,filter == .all || filter == .active else{return}
            studio.boardDisplayed(revision)
        }
        .refreshable { await studio.sync(); await studio.pollDesktops(); await studio.pollWorkflows(); await load() }
        .task(id:(studio.space?.scope ?? "")+(studio.space?.head.digest ?? "")) { await load() }
    }
    @ViewBuilder private var desktopList:some View {
        if filter != .backlog {
            if filter == .history && !studio.earlierDesktopHistory.isEmpty {
                Section("Previous desktop checkpoints") {
                    Text("These saved results are read-only while the current desktop syncs its own checkpoint.")
                        .font(.caption).foregroundStyle(.secondary)
                    ForEach(studio.earlierDesktopHistory) { feed in
                        ForEach(feed.items) { run in
                            NavigationLink {
                                List {
                                    Text("Earlier checkpoint · "+WorkflowSourceInfo.legacyName(nil,feed:feed.feed))
                                    if !run.tasks.isEmpty {StoredTaskGraph(nodes:run.liveNodes)}
                                    else {Text("No task details were saved.")}
                                }.navigationTitle(run.displayTitle)
                            } label: {
                                Label(run.displayTitle,systemImage:"clock.arrow.circlepath")
                            }
                        }
                    }
                }
            }
            if !studio.desktopProgress.isEmpty {
                Section {
                    HStack {
                        Image(systemName:"magnifyingglass").foregroundStyle(Color.quiet)
                        TextField("Find a workflow or desktop",text:$search).autocorrectionDisabled()
                        if !search.isEmpty { Button {search=""} label:{Image(systemName:"xmark.circle.fill").frame(width:44,height:44)}.accessibilityLabel("Clear search") }
                    }.frame(minHeight:44)
                }.listRowBackground(Color.panel)
            }
            let rows=matches
            if !rows.isEmpty {
                let byID=desktopByID
                let sources=studio.workflowSources
                Section((studio.liveIndex?.next==nil ? "On desktop · ":"Desktop results shown · ")+String(rows.count)) {
                    ForEach(rows) { item in
                        let source=byID[item.id]?.0
                        let saved=byID[item.id]?.1
                        NavigationLink {
                            LiveRunView(initial:item.row,additional: {
                                if let saved,let source {return AnyView(desktopDetail(saved,feed:source))}
                                return nil
                            }()).id(item.id)
                        } label: {
                            WorkflowLine(item:item,device:studio.desktopName(item.feed),visibility:sources.visibility(item.row),saved:saved)
                        }
                    }
                }.listRowBackground(Color.panel)
            } else if !search.isEmpty && filter == .all {
                ContentUnavailableView.search(text:search)
            }
        }
    }
    private func progress(_ run:DesktopActivity.Run) -> String {
        if run.gate == "planning-failed" { return "No tasks started" }
        if run.tasks.isEmpty { return "Blueprint" }
        return TaskGraphProgress(nodes:run.liveNodes,complete:run.taskListComplete).label
    }
    @ViewBuilder private func desktopDetail(_ initial:DesktopActivity.Run,feed:DesktopActivity) -> some View {
        if let current=studio.verifiedReviews?.desktop.first(where:{$0.id==feed.id}),
           let latest=current.items.first(where:{$0.id==initial.id}) {
            currentDesktopDetail(latest,feed:current)
        } else {
            ContentUnavailableView("Checking the desktop",systemImage:"arrow.triangle.2.circlepath",
                                   description:Text("Open the current workflow when its checkpoint finishes syncing."))
        }
    }
    private func currentDesktopDetail(_ initial:DesktopActivity.Run,feed:DesktopActivity) -> some View {
        let update=studio.liveDesktop?.first{$0.id==WorkflowSource.key(for:feed.feed)+"/"+initial.id}
        let display=initial.displaying(update,feed:feed.feed)
        let run=display.run
        let pause=update.flatMap { $0.stamp>=run.updated && run.gate=="approved" && run.unfinished ? $0.pauseLabel:nil }
        let key=feed.id+"/"+run.id
        let showRetry=Binding<Bool>(get:{desktopRetry==key},set:{if !$0 {desktopRetry=nil}})
        return List {
            if run.showsMergeChecks,let scope=studio.space?.scope {
                WorkflowMergeChecks(run:run,feed:feed.id,scope:scope)
            }else{
                Label(studio.desktopName(feed.id),systemImage:"desktopcomputer")
                Text(pause ?? (run.baseStateLabel=="Running" ? nil:display.hold?.title) ?? run.stateLabel)
                Text(progress(run)).font(.subheadline)
            }
            if pause==nil,let reason=display.hold?.message ?? run.queueExplanation {
                Label(reason,systemImage:"clock.arrow.circlepath").font(.callout)
            }
            if studio.delayedHistory.contains(feed.id) {
                Label("Recent activity is available. Earlier events are still syncing.",systemImage:"clock.arrow.circlepath").font(.caption)
            }
            if let info=run.activity,info.v==2,let stamp=info.observed,stamp>0,stamp<32503680000000 {
                HStack {Text("Last workflow change"); Text(Date(timeIntervalSince1970:Double(stamp)/1000),style:.relative)}
                    .font(.caption).foregroundStyle(.secondary)
            }
            if let info=run.activity,info.v==2,info.affected>0,info.affected<=10000,info.releases>=0,info.releases<=info.affected {
                Label("\(info.affected) waiting on this workflow · \(info.releases) with no other known dependency",systemImage:"point.3.connected.trianglepath.dotted").font(.caption)
                if let n=info.downstream,n>info.affected,n<=10000 {Text("\(n) across the full dependency chain").font(.caption)}
            }
            if (feed.pageHashes?.count ?? 0) > (studio.historyDepth[feed.id] ?? 2) {
                Button("Load earlier activity") { studio.moreHistory(feed.id) }
            }
            if let rows=studio.histories[feed.id]?[run.id] ?? run.transitions,!rows.isEmpty {
                DisclosureGroup("Activity (\(rows.count))") {
                    ForEach(rows,id:\.seq) { entry in
                        HStack(alignment:.firstTextBaseline) {
                            VStack(alignment:.leading,spacing:3) {
                                Text(entry.state.replacingOccurrences(of:"-",with:" ").capitalized).font(.callout.weight(.medium))
                                Text(entry.task ?? entry.kind.capitalized).font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Text(Date(timeIntervalSince1970:Double(entry.at)/1000),style:.relative).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
            }
            if run.gate == "planning-failed" || run.retryingPlan == true {
                Section(run.gate == "planning-failed" ? "Why planning stopped" : "Previous planning issue") {
                    Text(run.planningFailure ?? "The planner could not publish a verified blueprint. Check the desktop backlog for the failed step.")
                        .textSelection(.enabled)
                    if run.retryingPlan == true {
                        Label("Retrying this plan. No duplicate workflow was created.",systemImage:"arrow.clockwise")
                    } else {
                        Text("Autopilot retries temporary resource failures when capacity returns. For a required decision, review the backlog on the paired desktop.")
                            .font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
            if let count=run.unconfirmedRequests, count>0 {
                Section("Provider requests") {
                    Label("Waiting for confirmation (\(count))",systemImage:"clock.badge.exclamationmark")
                        .foregroundStyle(.orange)
                    Text("Check the provider’s history before requesting more output. Cancelling the workflow may leave a charge.")
                        .font(.footnote).foregroundStyle(.secondary)
                }
            }
            DesktopWorkflowControl(run:run,feed:feed.id,task:nil)
            if !studio.onlineFeeds.contains(feed.id) {
                Label("Last synced status. Reconnect this desktop for live updates.",systemImage:"clock")
            }
            Text("Updated " + Date(timeIntervalSince1970:Double(run.updated)/1000).formatted()).font(.caption)
            if run.allDone, run.mergeState == "merged", let commit=run.mergeCommit {
                Text("Merge commit " + String(commit.prefix(10))).font(.system(.caption,design:.monospaced))
            }
            if run.gate=="awaiting-approval" {
                if let scope=studio.space?.scope,let plan=run.plan {
                    DesktopReview(run:run,plan:plan,feed:feed.id,scope:scope)
                } else {
                    Label(run.reviewExplanation,systemImage:"arrow.triangle.2.circlepath")
                }
            }
            FailureReport(nodes:run.liveNodes,retryable:run.canRetry,complete:run.taskListComplete)
            if run.plan==nil && run.tasks.contains(where: { $0.deps != nil }) {
                let nodes=run.liveNodes
                if run.showsMergeChecks {
                    DisclosureGroup("Task dependencies"){StoredTaskGraph(nodes:nodes)}
                }else{StoredTaskGraph(nodes:nodes)}
            }
            if run.canRetry {
                Button("Review and retry on desktop") { desktopRetry=key }
                    .disabled(working || !current)
                    .confirmationDialog("Queue this retry for the paired desktop?",isPresented:showRetry,titleVisibility:.visible) {
                        Button("Approve retry of unfinished tasks") { Task { await retryDesktop(run,feed:feed.id) } }
                    }
            }
            if let message { Text(message).font(.callout) }
            if !run.showsMergeChecks {
                ForEach(run.tasks) { task in
                    DesktopTaskSummary(run:run,feed:feed.id,task:task,current:true)
                }
            }
        }.navigationTitle(run.showsMergeChecks ? "Merge review":run.displayTitle)
    }
    private func load() async {
        guard let base = studio.space else { checkpoint=nil; return }
        do {
            let items=try await studio.client().sharedBacklog(in:base)
            try Task.checkCancellation()
            guard studio.space?.scope == base.scope, studio.space?.head == base.head else { return }
            backlog=items; checkpoint=base.head; message=nil
        } catch is CancellationError { }
        catch { if !Task.isCancelled { message=error.localizedDescription; checkpoint=nil } }
    }
    private func retryDesktop(_ run:DesktopActivity.Run,feed:String) async {
        guard current,!working,let base=studio.space else { return }
        working=true
        message="Sending retry to the paired desktop…"
        defer { working=false }
        do {
            let api=try await studio.client()
            guard studio.space?.scope==base.scope && studio.space?.head==base.head else { throw Issue.stale }
            let state=try await api.retryDesktop(run,feed:feed,in:base)
            message=state=="queued" ? "Retry queued for the paired desktop. It will run when Studio is connected." : "Desktop retry started."
        } catch let conflict as ActionConflict {
            message=studio.conflictMessage(conflict,feed:feed)
        } catch {
            message="Retry unconfirmed. Refresh this workflow and check desktop status before sending another request."
        }
    }
    private func save(_ next: SharedBacklog) async {
        guard !working, current, let base=studio.space else { return }
        working=true
        defer { working=false }
        do {
            _ = try await studio.write(in:base) { api in try await api.saveBacklog(next,in:base) }
            message=nil
            await load()
        } catch { message=error.localizedDescription }
    }
    private func add() async {
        let text=newItem.trimmingCharacters(in:.whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        let id=UUID().uuidString.lowercased()
        var next=backlog
        next.items.append(.init(id:id,prompt:text,priority:priority,status:"queued"))
        await save(next)
        if backlog.items.contains(where:{$0.id==id}) { newItem="" }
    }
    private func move(_ item:SharedBacklog.Item, by delta:Int) async {
        let queued=backlog.items.indices.filter { backlog.items[$0].status=="queued" }
        guard let from=queued.firstIndex(where:{backlog.items[$0].id==item.id}),queued.indices.contains(from+delta) else { return }
        var next=backlog
        next.items.swapAt(queued[from],queued[from+delta]); await save(next)
    }
    private func edit(_ item:SharedBacklog.Item,retry:Bool) async {
        do {
            var next=backlog
            if retry { try next.retry(item) } else { try next.remove(item) }
            await save(next)
        } catch { message=error.localizedDescription }
    }
    private func plan(_ item:SharedBacklog.Item) async {
        guard current,!working,let base=studio.space,let p=studio.profile else { return }
        working=true
        defer { working=false }
        do {
            let input="plan backlog "+item.id
            let draft=try ProjectTool(role:"studio",tool:"codex").draft(input:input,space:base,commit:p.commit)
            try await studio.submitTask(draft)
            message="Planning request queued. Follow it in Jobs & artifacts."
        } catch { message=error.localizedDescription }
    }
}

private struct WorkflowLine:View {
    let item:DesktopProgress
    let device:String
    let visibility:WorkflowVisibility
    private var online:Bool {visibility == .current}
    let saved:DesktopActivity.Run?
    var body:some View {
        let progress=TaskGraphPreview(item.row,checkpoint:saved).progress
        let state=item.row.state.replacingOccurrences(of:"-",with:" ").replacingOccurrences(of:"_",with:" ")
        let warning=state.contains("block") || state.contains("approval") || state.contains("pause") || item.row.recovery != nil
        let tint:Color=state.contains("fail") ? .red : warning ? .orange : item.running && online ? .signal : .linkBlue
        VStack(alignment:.leading,spacing:7){
            Text(item.row.title).font(.body.weight(.medium)).lineLimit(3).fixedSize(horizontal:false,vertical:true)
            ViewThatFits(in:.horizontal){
                HStack {status(state,tint);Spacer();countLabel(progress)}
                VStack(alignment:.leading){status(state,tint);countLabel(progress)}
            }.font(.subheadline)
            if online,let hold=item.row.recovery { RecoveryNotice(hold:hold) }
            if let total=progress.total,total>0 { ProgressView(value:Double(progress.done),total:Double(total)).tint(tint).accessibilityLabel("Completed tasks") }
            HStack(spacing:5){
                Image(systemName:"desktopcomputer")
                Text(device).lineLimit(1).truncationMode(.middle)
                Spacer(minLength:4)
                if let hint=visibility.hint {Text(hint)}
                else {Text(Date(timeIntervalSince1970:Double(item.row.stamp)/1000),style:.relative).monospacedDigit()}
            }.font(.caption).foregroundStyle(Color.quiet)
        }.padding(.vertical,7).accessibilityElement(children:.combine)
    }
    private func status(_ text:String,_ tint:Color)->some View {
        Label(visibility.label(item.row),
              systemImage:!online ? "clock" : item.running ? "waveform" : text.contains("block") ? "exclamationmark.triangle":"circle.fill")
            .foregroundStyle(!online ? Color.quiet : tint)
    }
    @ViewBuilder private func countLabel(_ progress:TaskGraphProgress)->some View {
        if progress.loaded>0 {Text(progress.label).monospacedDigit().foregroundStyle(Color.quiet)}
        else {Text("View activity").foregroundStyle(Color.linkBlue)}
    }
}

private struct WorkflowConflictChoices:View {
    let source:String
    let review:WorkflowMerge
    let base:Workspace
    @Binding var picks:[String:Bool]
    private var files:[String:Entry] { Dictionary(base.visible.map{($0.path,$0)},uniquingKeysWith:{first,_ in first}) }
    var body:some View {
        let lookup=files
        Section {
            Text("A project file changed after this run started. Compare the versions and choose what to keep. Unrelated edits stay in place.")
            ForEach(review.conflicts) { conflict in
                let key=review.choiceKey(conflict.id)
                VStack(alignment:.leading,spacing:9) {
                    Label(conflict.id,systemImage:"arrow.triangle.branch").font(.headline).textSelection(.enabled)
                    if conflict.files.count>1 {
                        Text("This choice includes the asset and its Unity metadata.").font(.caption).foregroundStyle(.secondary)
                    }
                    if conflict.locked {
                        Text("The matching asset or metadata changed outside the proposal. Keep the current pair and request another edit.").font(.callout).foregroundStyle(.orange)
                    }
                }
                ForEach(conflict.files) { file in
                    let now=lookup[file.path]
                    let result=lookup["_Staging/Workflows/"+source+"/"+file.path]
                    let name=String(file.path.split(separator:"/").last ?? "File")
                    if let now {
                        NavigationLink { FileDetail(space:base,entry:now) } label: {
                            Label("Project · "+name,systemImage:"folder")
                        }
                    } else { Text("Project · "+name+" is absent").foregroundStyle(.secondary) }
                    if file.after==nil {
                        Label("Proposed change removes "+name,systemImage:"minus.circle").foregroundStyle(.orange)
                    } else if let result,result.blob?.h==file.after {
                        NavigationLink { FileDetail(space:base,entry:result) } label: {
                            Label("Proposed · "+name,systemImage:"square.stack.3d.up")
                        }
                        if let now,let a=now.blob,let b=result.blob,max(a.size,b.size)<=262144,WorkflowTextComparison.supports(file.path) {
                            NavigationLink { WorkflowTextComparison(base:base,current:now,proposed:result) } label: {
                                Label("Compare text",systemImage:"text.line.first.and.arrowtriangle.forward")
                            }
                        }
                    } else { Label("Sync the proposed file again",systemImage:"exclamationmark.triangle").foregroundStyle(.orange) }
                }
                HStack {
                    Button { picks[key]=false } label: {
                        Label("Keep project",systemImage:picks[key]==false ? "checkmark.circle.fill":"circle")
                    }
                    if !conflict.locked {
                        Spacer()
                        Button { picks[key]=true } label: {
                            Label("Use proposed version",systemImage:picks[key]==true ? "checkmark.circle.fill":"circle")
                        }
                    }
                }.buttonStyle(.borderless).font(.callout.weight(.semibold)).padding(.vertical,5)
            }
        } header: { Text("Resolve conflicts · \(review.conflicts.count)") } footer: {
            Text("Review every choice before applying. Run QA on the combined files after syncing.")
        }
    }
}

private struct WorkflowTextComparison:View {
    let base:Workspace
    let current,proposed:Entry
    @EnvironmentObject private var studio:Studio
    @State private var lines:[Line]=[]
    @State private var message:String?
    private struct Line:Identifiable {
        let id:Int
        let kind:String
        let text:String
    }
    static func supports(_ path:String)->Bool {
        ["cs","md","json","txt","prefab","asset","unity","meta","mat","shader","uss","uxml","asmdef","xml","toml","anim","controller","cginc","hlsl","csv","js","py"].contains((path as NSString).pathExtension.lowercased())
    }
    var body:some View {
        List {
            Section {
                Text(current.path).font(.callout.monospaced()).textSelection(.enabled)
                HStack { Text("− Project").foregroundStyle(.red); Text("+ Proposed").foregroundStyle(.green) }
            }
            if let message { Text(message) }
            else if lines.isEmpty {ProgressView("Comparing verified files…")}
            ForEach(lines) { line in
                Text(verbatim:line.kind+" "+line.text).font(.caption.monospaced()).textSelection(.enabled)
                    .foregroundStyle(line.kind=="+" ? Color.green:line.kind=="−" ? Color.red:Color.secondary)
                    .listRowSeparator(.hidden).listRowInsets(.init(top:2,leading:12,bottom:2,trailing:12))
            }
        }.navigationTitle("Compare text").navigationBarTitleDisplayMode(.inline)
        .task(id:base.head.digest) {
            lines=[];message=nil
            do {
                let api=try await studio.client()
                async let left=api.contents(current,in:base)
                async let right=api.contents(proposed,in:base)
                let (a,b)=try await (left,right)
                try Task.checkCancellation()
                guard !a.contains(0),!b.contains(0),let original=String(data:a,encoding:.utf8),let next=String(data:b,encoding:.utf8) else { throw Issue.invalid }
                if a==b { message="The files are identical.";return }
                let x=original.components(separatedBy:"\n"),y=next.components(separatedBy:"\n")
                var start=0,end=0
                while start<min(x.count,y.count) && x[start]==y[start] {start+=1}
                while end<min(x.count,y.count)-start && x[x.count-end-1]==y[y.count-end-1] {end+=1}
                let old=Array(x[start..<(x.count-end)]),new=Array(y[start..<(y.count-end)])
                guard old.count+new.count<=6000 else {message="This change is large. Open each version to inspect it.";return}
                var result=[Line]()
                func emit(_ kind:String,_ text:String) {
                    result.append(.init(id:result.count,kind:kind,text:text))
                }
                if start>3 {emit("…","\(start-3) unchanged lines")}
                for line in x[max(0,start-3)..<start] {emit(" ",line)}
                if old.count+new.count<=1200 {
                    var removed=Set<Int>(),added=Set<Int>()
                    for edit in new.difference(from:old) {
                        switch edit {
                        case .remove(let n,_,_):removed.insert(n)
                        case .insert(let n,_,_):added.insert(n)
                        }
                    }
                    var i=0,j=0
                    while i<old.count || j<new.count {
                        if i<old.count && (removed.contains(i) || j==new.count) {emit("−",old[i]);i+=1}
                        else if j<new.count && (added.contains(j) || i==old.count) {emit("+",new[j]);j+=1}
                        else { emit(" ",old[i]);i+=1;j+=1 }
                    }
                } else {
                    for text in old {emit("−",text)}
                    for text in new {emit("+",text)}
                }
                for text in x.suffix(end).prefix(3) {emit(" ",text)}
                if end>3 {emit("…","\(end-3) unchanged lines")}
                lines=result
            } catch {if !Task.isCancelled {message="Couldn’t compare these versions. Open the original files or refresh the run."}}
        }
    }
}

struct WorkflowDetail: View {
    @EnvironmentObject var studio: Studio
    let flow: WorkspaceWorkflow
    var liveRun:LiveRun? = nil
    @Environment(\.dismiss) private var dismissWorkflow
    @State private var confirmingRemoval=false
    @State private var feedback=""
    @State private var action: String?
    @State private var reviewing: WorkflowRecord.Execution.AssetReview?
    @State private var message: String?
    @State private var working=false
    @State private var sent=false
    @State private var fileChoices=[String:Bool]()
    @State private var revising=false
    @State private var dependencies=false
    @State private var inspecting:String?
    private var taskNodes:[LiveNode] {
        data.blueprint.tasks.map { task in
            let state=data.execution?.tasks.first { $0.id==task.id }
            return LiveNode(id:task.id,title:task.title,role:task.role,status:state?.state ?? "planned",deps:task.deps,summary:state?.summary ?? (state?.state=="failed" ? nil:task.detail))
        }
    }
    private var data: WorkflowRecord { flow.value }
    private func mergeReview(_ base:Workspace)->WorkflowMerge? {
        guard data.standaloneAsset==nil,data.gate=="ready-for-review",base.visible.contains(flow.entry),
              let hash=flow.entry.blob?.h else {return nil}
        return WorkflowMerge(changes:data.execution?.changes ?? [],space:base,card:hash)
    }
    private var mergeReady:Bool {
        if data.standaloneAsset != nil {return currentAsset}
        guard let base=studio.space,let review=mergeReview(base),review.suffix(fileChoices) != nil else{return false}
        let versions=Dictionary(base.visible.map{($0.path,$0.blob!.h)},uniquingKeysWith:{a,_ in a})
        return review.changes.allSatisfy { c in
            c.after==nil || versions["_Staging/Workflows/"+flow.id+"/"+c.path]==c.after
        }
    }
    private var currentAsset:Bool {
        guard let proposal=data.standaloneAsset else {return true}
        guard let base=studio.space,base.visible.contains(flow.entry) else {return false}
        return proposal.matches(base.visible,source:flow.id)
    }
    private var hasFeedback:Bool { !feedback.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty }
    private var feedbackReady:Bool { hasFeedback && feedback.trimmingCharacters(in:.whitespacesAndNewlines).utf8.count<=4000 }
    private var decisionPrompt:String {
        if action=="apply",let base=studio.space,let review=mergeReview(base),!review.conflicts.isEmpty {
            let kept=review.conflicts.filter {fileChoices[review.choiceKey($0.id)]==false}.count
            return "Apply the reviewed combination to \(studio.workspaceName)? Keep \(kept) of \(review.conflicts.count) conflicting groups from the current project. Run QA again afterwards."
        }
        if action=="close" {return "Close this workflow without merging? Its task history stays available. You won’t be able to retry this run."}
        if action=="followup" {return "Close this run and add one follow-up to the shared backlog? A desktop with Autopilot enabled may start it automatically."}
        if data.standaloneAsset==nil {return "Submit this decision for the displayed blueprint?"}
        switch action {
        case "asset-accept":return "Prepare these files for import? You’ll confirm before they’re added to the game."
        case "asset-send-back":return "Add a revision request with your feedback to the shared backlog?"
        case "asset-reject":return "Reject this asset and keep the staged source?"
        case "apply":return "Add these verified files to the project? Unity will import them on refresh."
        default:return "Discard this import and keep the staged source?"
        }
    }
    var body: some View {
        List {
            Section {
                VStack(alignment:.leading,spacing:10) {
                    Text(data.blueprint.title).font(.title2.bold())
                    StageLabel(title:data.stateLabel,tone:data.needsReview ? .orange:.signal)
                    if let base=studio.space,let entry=flow.cover(in:base) {
                        ProjectThumbnail(entry:entry,base:base).frame(height:128)
                            .overlay(alignment:.bottomLeading){CoverCaption(entry:entry)}
                            .clipShape(RoundedRectangle(cornerRadius:9))
                    }
                    Text(data.blueprint.summary).textSelection(.enabled)
                }.padding(.vertical,3)
            }.listRowBackground(Color.ink)
            if let liveRun {
                NavigationLink {LiveRunView(initial:liveRun)} label:{Label("Run activity",systemImage:"waveform")}
            }
            if let job=studio.jobs.first(where:{$0.id==flow.id}) {
                NavigationLink { Detail(id:job.id,liveRun:liveRun) } label:{
                    Label(job.recovery?.pending==true ? "Review saved files":"Job details and files",systemImage:"doc.on.doc")
                }
            }
            Section("Devlog video") {
                CloudWorkflowFilm(idea:flow.id)
            }.listRowBackground(Color.panel)
            if !data.blueprint.tasks.isEmpty {
                FailureReport(nodes:taskNodes,retryable:data.canRetry)
                Section {
                    HStack {
                        Text("Blueprint").font(.headline)
                        Spacer()
                        Button(dependencies ? "Task list" : "Dependencies") {dependencies.toggle()}
                            .font(.footnote).buttonStyle(.borderless).frame(minHeight:44)
                    }
                    if dependencies {
                        TaskGraph(nodes:taskNodes,selection:$inspecting)
                            .listRowInsets(EdgeInsets())
                        if let node=taskNodes.first(where:{$0.id==inspecting}) {
                            Text(node.title).font(.headline)
                            Text(node.role+" · "+node.status).font(.footnote)
                            if let text=node.summary {Text(text).textSelection(.enabled)}
                        }
                    } else {
                        ForEach(data.blueprint.tasks) { t in
                            DisclosureGroup {
                                Text(t.detail).textSelection(.enabled)
                                if !t.deps.isEmpty { Text("Depends on "+t.deps.joined(separator:", ")).font(.caption) }
                                if let state=data.execution?.tasks.first(where:{$0.id==t.id}) {
                                    Text(state.state.capitalized).font(.caption)
                                    if let attempts=state.attempts { Text("Attempts: \(attempts)").font(.caption) }
                                    if let summary=state.summary, !summary.isEmpty { Text(summary).textSelection(.enabled) }
                                }
                            } label:{
                                HStack {
                                    Text(t.title).font(.subheadline.weight(.medium))
                                    Spacer()
                                    Text(ToolListing.name(t.role)).font(.caption).foregroundStyle(Color.quiet).multilineTextAlignment(.trailing)
                                }
                            }
                        }
                    }
                }.listRowBackground(Color.panel)
            }
            if let pending=data.execution?.proposals,!pending.isEmpty {
                Section {
                    ForEach(Array(pending.enumerated()),id:\.offset) { _,proposal in
                        VStack(alignment:.leading,spacing:6) {
                            Text(proposal.kind=="memory" ? "Role memory" : "Backlog item").bold()
                            Text(proposal.role+(proposal.priority.map { " · Priority "+String($0) } ?? "")).font(.caption)
                            if let heading=proposal.heading,!heading.isEmpty { Text(heading).font(.subheadline) }
                            Text(proposal.text).textSelection(.enabled)
                        }
                    }
                } header: { Text("Follow-ups") } footer: {
                    Text(data.gate=="applied" ? "Included in the applied result." : data.gate=="discarded" ? "Discarded with the result." : "Applying this run also saves these follow-ups. Discarding it leaves them out.")
                }
            }
            if flow.historyMarker != nil {
                Button("Delete run",role:.destructive){confirmingRemoval=true}
                    .disabled(working || sent)
                    .confirmationDialog("Remove this report from shared run history?",isPresented:$confirmingRemoval,titleVisibility:.visible){
                        Button("Delete run",role:.destructive){
                            Task {
                                guard let base=studio.space else{return}
                                working=true
                                defer {working=false}
                                do {
                                    _=try await studio.write(in:base){api in try await api.removeWorkflow(flow,in:base)}
                                    await studio.refreshReviewIndex()
                                    dismissWorkflow()
                                }catch{message="The report changed or couldn’t be removed. Refresh and try again."}
                            }
                        }
                        Button("Keep run",role:.cancel){}
                    } message:{Text("Project files and saved work are kept. A later retry will appear again.")}
            }
            if data.canClose || data.canRetry {
                Section("Next steps") {
                    if data.gate=="merge-needs-review" {
                        Label("The worker could not verify a complete merge. Review the task results and asset decisions above.",systemImage:"arrow.triangle.branch")
                    }
                    if data.canRetry {
                        Button("Retry failed tasks") { action="retry" }
                        Text("Resumes failed tasks and cancelled dependents. Completed tasks stay complete.").font(.footnote).foregroundStyle(.secondary)
                    }
                    if data.canClose {
                        Button("Return to backlog") { action="followup" }
                        Text("Creates a new priority 3 item linked to this report. A desktop with Autopilot enabled may start it automatically.").font(.footnote).foregroundStyle(.secondary)
                        Button("Close without merging",role:.destructive) { action="close" }
                        Text("Both options close this run. The report stays in history. No changes from this run will be applied to the game.").font(.footnote).foregroundStyle(.secondary)
                    }
                }.disabled(working || sent)
            }
            if let closure=data.execution?.closure {
                Section("Outcome") {
                    Label("Closed without merging",systemImage:"checkmark.circle")
                    if let id=closure.followup {
                        Text("Follow-up added to the shared backlog.").font(.callout)
                        Text(id).font(.caption.monospaced()).textSelection(.enabled)
                        NavigationLink("Open backlog"){BacklogView()}
                    }
                }
            }
            if !data.blueprint.critique.isEmpty {
                Section("Critique") {
                    ForEach(Array(data.blueprint.critique.enumerated()),id:\.offset) { _,finding in
                        VStack(alignment:.leading,spacing:5) {
                            Text(finding.title).bold()
                            Text(finding.role+" · "+finding.severity).font(.caption)
                            Text(finding.detail); Text(finding.suggestion)
                        }
                    }
                }
            }
            if let offer=data.standaloneAsset,data.needsReview {
                Section {
                    if data.gate=="awaiting-asset-review" {
                        ForEach(offer.files.indices,id:\.self) { index in
                            let file=offer.files[index]
                            VStack(alignment:.leading,spacing:4) {
                                Text(file.target).textSelection(.enabled)
                                Text("From "+file.original).font(.caption).foregroundStyle(.secondary)
                            }
                        }
                        Text("Accept prepares the listed files. Apply adds them to the game. Send back adds your feedback to the shared backlog.").font(.footnote)
                    }
                    if !currentAsset {
                        Label("A source, preview or destination changed. Refresh Studio and check the latest review before importing.",systemImage:"exclamationmark.triangle").foregroundStyle(.orange)
                    }
                } header: { if data.gate=="awaiting-asset-review" {Text("Import destinations")} }
            }
            if data.gate=="awaiting-asset-review", let reviews=data.execution?.reviews, !reviews.isEmpty {
                Section("Assets for your review") {
                    TextField("Feedback for a revision or rejection",text:$feedback,axis:.vertical).lineLimit(2...6)
                    if hasFeedback {
                        Text(feedbackReady ? "Clear feedback to accept this asset." : "Shorten feedback to 4,000 bytes.").font(.caption)
                    }
                    ForEach(reviews) { review in
                        VStack(alignment:.leading,spacing:8) {
                            Text(review.assetId).bold()
                            Text("\(review.kind) · \(review.role) · Revision \(review.revision)").font(.caption)
                            if !review.notes.isEmpty { Text(review.notes) }
                            ForEach([review.asset]+review.previews,id:\.path) { file in
                                if let base=studio.space,
                                   let entry=base.visible.first(where:{$0.path==file.path && $0.blob?.h==file.hash}) {
                                    NavigationLink { FileDetail(space:base,entry:entry) } label: {
                                        Label(file.path.split(separator:"/").last.map(String.init) ?? "Preview",systemImage:"doc")
                                    }
                                }
                            }
                            Button("Accept asset") { reviewing=review; action="asset-accept" }.buttonStyle(EditorButton(primary:true)).disabled(!currentAsset || hasFeedback)
                            Button(data.standaloneAsset == nil ? "Send asset back" : "Send back to backlog") { reviewing=review; action="asset-send-back" }.disabled(!feedbackReady)
                            Button("Reject asset",role:.destructive) { reviewing=review; action="asset-reject" }.disabled(!feedbackReady)
                        }
                    }
                }.disabled(working || sent)
            }
            if let base=studio.space,let review=mergeReview(base),!review.conflicts.isEmpty {
                WorkflowConflictChoices(source:flow.id,review:review,base:base,picks:$fileChoices)
            }
            if let resolved=data.execution?.resolution {
                Section("Reviewed selection") {
                    LabeledContent("Files published",value:String(resolved.published))
                    ForEach(resolved.preserved,id:\.self) { name in Label("Kept project · "+name,systemImage:"checkmark.shield") }
                    if !resolved.preserved.isEmpty {Text("Run QA on the combined files.").font(.footnote).foregroundStyle(.orange)}
                }
            }
            if let changes=data.execution?.changes, !changes.isEmpty {
                Section("Proposed changes") {
                    ForEach(changes) { change in
                        let staged="_Staging/Workflows/"+flow.id+"/"+change.path
                        if let base=studio.space, let entry=base.visible.first(where:{$0.path==staged}),entry.blob?.h==change.after {
                            NavigationLink { FileDetail(space:base,entry:entry) } label: {
                                VStack(alignment:.leading) { Text(change.path); Text("\(change.bytes) bytes").font(.caption) }
                            }
                        } else { Text(change.path+" · "+(change.after==nil ? "removed" : "preview unavailable")) }
                    }
                }
            }
            if data.gate=="ready-for-review" {
                Section(data.standaloneAsset == nil ? "Merge decision" : "Import decision") {
                    Button(data.standaloneAsset == nil ? "Apply changes to project" : "Apply verified files") { action="apply" }.buttonStyle(EditorButton(primary:true)).disabled(!mergeReady)
                    if !mergeReady && data.standaloneAsset==nil {
                        Text("Resolve each conflict and sync the reviewed files before applying.").font(.footnote).foregroundStyle(.orange)
                    }
                    Button("Discard proposed changes",role:.destructive) { action="discard" }
                }.disabled(working || sent)
            }
            if let message,data.gate != "awaiting-approval" { Text(message).font(.callout) }
        }
        .navigationTitle(data.standaloneAsset == nil ? "Feature blueprint" : "Asset review")
        .navigationBarTitleDisplayMode(.inline)
        .scrollContentBackground(.hidden).background(Color.ink)
        .safeAreaInset(edge:.bottom,spacing:0) {
            if data.gate=="awaiting-approval" {
                VStack(alignment:.leading,spacing:9) {
                    if let message {Text(message).font(.footnote).foregroundStyle(sent ? Color.signal:.orange)}
                    if !sent {
                        if revising {
                            TextField("What should change?",text:$feedback,axis:.vertical).lineLimit(2...5).textFieldStyle(.roundedBorder)
                            HStack {
                                Button("Cancel") {revising=false;feedback=""}
                                Spacer()
                                Button("Reject",role:.destructive){action="reject"}.disabled(!feedbackReady)
                                Button("Send back"){action="revise"}.disabled(!feedbackReady)
                            }.frame(minHeight:44)
                        } else {
                            HStack {
                                Button("Request changes") {revising=true}.buttonStyle(EditorButton())
                                Button("Approve plan") {action="approve"}.buttonStyle(EditorButton(primary:true))
                            }
                        }
                    } else {Button("Done"){dismissWorkflow()}.buttonStyle(EditorButton(primary:true))}
                }.disabled(working).padding(12).background(Color.chrome)
            }
        }
        .confirmationDialog(decisionPrompt,isPresented:Binding(get:{action != nil},set:{ if !$0 { action=nil } }),titleVisibility:.visible) {
            if let choice=action { Button(confirmation(choice)) { Task { await decide(choice) } } }
        }
    }
    private func confirmation(_ choice:String) -> String {
        switch choice {
        case "retry": return "Retry failed tasks and their cancelled dependents"
        case "close": return "Close without merging"
        case "followup": return "Close and add follow-up"
        case "approve": return "Approve and queue run"
        case "revise": return "Send revision request"
        case "apply": return "Apply reviewed changes"
        case "discard": return "Discard changes"
        case "asset-accept": return "Accept reviewed asset"
        case "asset-send-back": return "Request asset revision"
        case "asset-reject": return "Reject reviewed asset"
        default: return "Reject blueprint"
        }
    }
    private func decide(_ choice:String) async {
        guard !working,!sent,let base=studio.space,let p=studio.profile else { return }
        working=true
        defer { working=false }
        do {
            let api=try await studio.client()
            guard let latest=try await api.workflows(in:base).first(where:{$0.id==flow.id}),
                  latest.report==flow.report,latest.entry==flow.entry,latest.value.gate==data.gate else { throw Issue.stale }
            if choice=="apply" || choice=="asset-accept" {
                guard currentAsset,choice != "asset-accept" || !hasFeedback else {throw Issue.stale}
            }
            let reason=choice=="approve" ? "Accept the displayed blueprint." : feedback
            let input: String
            if choice.hasPrefix("asset-") {
                guard data.gate=="awaiting-asset-review", let hash=flow.entry.blob?.h, hash.isDigest,
                      let review=reviewing, let item=latest.value.execution?.reviews?.first(where:{$0.id==review.id}),
                      item.revision==review.revision, item.asset.hash==review.asset.hash else { throw Issue.stale }
                let verb=String(choice.dropFirst(6)), note=feedback.trimmingCharacters(in:.whitespacesAndNewlines)
                guard ["accept","reject","send-back"].contains(verb), verb=="accept" || (!note.isEmpty && note.utf8.count<=4000) else { throw Issue.invalid }
                input="review asset \(flow.id) \(hash) \(item.id) \(verb)"+(verb=="accept" ? "" : ": "+note)
            } else if choice=="close" || choice=="followup" {
                guard let hash=flow.entry.blob?.h,base.scope==studio.space?.scope,base.head==studio.space?.head else {throw Issue.stale}
                input=try latest.value.closeCommand(original:flow.id,digest:hash,followup:choice=="followup")
            } else if choice=="retry" {
                guard latest.value.canRetry, let hash=flow.entry.blob?.h, hash.isDigest else { throw Issue.stale }
                input="retry workflow "+flow.id+" "+hash
            } else if ["apply","discard"].contains(choice) {
                guard data.gate=="ready-for-review", let hash=flow.entry.blob?.h, hash.isDigest else { throw Issue.stale }
                var suffix=""
                if choice=="apply",data.standaloneAsset==nil {
                    guard mergeReady,base.scope==studio.space?.scope,base.head==studio.space?.head,
                          let review=mergeReview(base),let selected=review.suffix(fileChoices) else {throw Issue.stale}
                    suffix=selected
                }
                input=choice+" workflow "+flow.id+" "+hash+suffix
            } else {
                input=try data.command(action:choice,original:flow.id,note:reason)
            }
            let draft=try ProjectTool(role:"studio",tool:"codex").draft(input:input,space:base,commit:p.commit)
            try await studio.submitTask(draft)
            sent=true; message="Decision queued. Return to Runs for the synced result."
        } catch { message=error.localizedDescription }
    }
}

struct ReviewCenter:View {
    @EnvironmentObject private var studio:Studio
    @State private var refreshing=false
    @State private var refreshed:Date?
    @State private var history=false
    private var summary:ReviewSummary {studio.reviewSummary}
    private var index:ReviewIndex? {studio.verifiedReviews}
    private var cloud:[WorkspaceWorkflow] {(index?.cloud ?? []).filter{$0.value.needsReview}}
    private func offered(_ feed:DesktopActivity)->[DesktopActivity.Run] {
        let device=studio.devices.first{$0.feed==feed.feed}
        return feed.items.filter{$0.waitsForMerge(on:device,feed:feed.feed) || $0.gate=="awaiting-approval"}
            .sorted {lhs,rhs in
                let a=lhs.canRepair(on:device,feed:feed.feed),b=rhs.canRepair(on:device,feed:feed.feed)
                return a != b ? a:lhs.updated>rhs.updated
            }
    }
    private var desktops:[DesktopActivity] {(index?.desktop ?? []).filter{!offered($0).isEmpty}}
    private var reviewed:[Job] {
        studio.jobs.filter { job in
            if let recovery=job.recovery {return recovery.scope==studio.space?.scope && !recovery.pending}
            return job.state=="done" && job.plan.last=="review"
        }
    }
    var body:some View {
        List {
            if !history && (summary.total>0 || refreshed != nil) {
                VStack(alignment:.leading,spacing:5) {
                    Text(summary.total==1 ? "1 pending review":"\(summary.total) pending reviews").font(.title2.bold())
                    let counts=[summary.phone>0 ? "\(summary.phone) ready here":nil,summary.waiting>0 ? "\(summary.waiting) waiting":nil,summary.mac>0 ? "\(summary.mac) on desktop":nil].compactMap{$0}
                    if !counts.isEmpty {Text(counts.joined(separator:" · ")).font(.subheadline).foregroundStyle(Color.quiet)}
                    if let refreshed,studio.note==nil,!studio.deviceError,studio.reviewError==nil {
                        Text("Updated "+refreshed.formatted(date:.omitted,time:.standard)).font(.caption).foregroundStyle(Color.quiet)
                    }
                }.listRowBackground(Color.clear).listRowInsets(EdgeInsets(top:0,leading:0,bottom:8,trailing:0))
            }
            if studio.deviceError || studio.reviewError != nil || studio.note != nil {
                Section("Sync status") {
                    if studio.deviceError { Label("Desktop status unavailable",systemImage:"desktopcomputer.trianglebadge.exclamationmark") }
                    if let message=studio.reviewError { Text(message) }
                    if let note=studio.note { Text(note) }
                    Button("Refresh reviews") { Task { await refresh() } }
                }.foregroundStyle(.orange)
            } else if studio.deviceCheck==nil || index==nil {
                ProgressView("Checking the workspace and connected desktops…")
            }
            if history { recent } else { inbox }
        }
        .navigationTitle(history ? "Recent decisions":"Review").navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement:.topBarLeading){
                Button{history.toggle()}label:{Text(history ? "Inbox":"History")}
                    .accessibilityLabel(history ? "Pending reviews":"Recent decisions")
            }
            ToolbarItem(placement:.topBarTrailing) {
                Button {Task{await refresh()}}label:{
                    if refreshing {ProgressView()}else{Image(systemName:"arrow.clockwise")}
                }.accessibilityLabel("Refresh pending decisions").disabled(refreshing)
            }
        }
        .refreshable {await refresh()}
        .scrollContentBackground(.hidden).background(Color.ink)
    }
    private func refresh() async {
        guard !refreshing else{return}
        refreshing=true;defer{refreshing=false}
        async let desktops:Void=studio.pollDesktops()
        await studio.sync()
        await studio.refreshReviewIndex()
        await desktops
        refreshed=Date()
    }
    @ViewBuilder private var inbox:some View {
        if summary.total==0,studio.deviceCheck != nil,index != nil,!studio.deviceError,studio.reviewError==nil,studio.note==nil {
            ContentUnavailableView("You’re caught up",systemImage:"checkmark.circle",description:Text("New requests will appear here."))
        }
        if let scope=studio.space?.scope {
            ForEach(desktops) { feed in
                let device=studio.devices.first{$0.feed==feed.feed}
                Section(studio.desktopName(feed.feed)){
                    ForEach(offered(feed)){run in
                        let repair=device?.repairs?.first{$0.id==run.id && $0.stage != "advice"}
                        NavigationLink {
                            List {
                                if run.showsMergeChecks {
                                    WorkflowMergeChecks(run:run,feed:feed.feed,scope:scope)
                                }else if let plan=run.plan{
                                    DesktopReview(run:run,plan:plan,feed:feed.feed,scope:scope)
                                }else{VStack(alignment:.leading,spacing:10) {
                                    Text(run.displayTitle).font(.headline)
                                    Text(run.stateLabel).foregroundStyle(.secondary)
                                    Label(run.reviewExplanation,systemImage:"arrow.triangle.2.circlepath")
                                    Button("Refresh from desktop"){Task{await refresh()}}
                                }}
                            }.scrollContentBackground(.hidden).background(Color.ink)
                                .navigationTitle(run.showsMergeChecks ? "Merge review":"Blueprint").navigationBarTitleDisplayMode(.inline)
                        }label:{
                            VStack(alignment:.leading,spacing:8){
                                if run.mergeBlocked {
                                    Label("Merge blocked",systemImage:"exclamationmark.triangle.fill").font(.caption.bold()).foregroundStyle(.orange)
                                }
                                Text(run.displayTitle).font(.headline)
                                if device?.connected != true {Label("Waiting for desktop",systemImage:"clock").foregroundStyle(Color.quiet)}
                                else if run.manualPause==true {Text("Workflow paused").foregroundStyle(Color.quiet)}
                                else if let pending=studio.repairRequests[feed.feed+"/"+run.id],pending.pending {
                                    HStack{ProgressView();Text(pending.progress)}
                                } else if run.mergeBlocked {
                                    Label(repair?.inboxLabel ?? "View merge checks",systemImage:repair?.busy==true ? "clock":"doc.text.magnifyingglass").foregroundStyle(Color.linkBlue)
                                }else if run.showsMergeChecks {Label("View merge checks",systemImage:"checklist").foregroundStyle(Color.linkBlue)}
                                else if run.plan==nil {Text("Review on desktop").foregroundStyle(.orange)}
                                else {Text("Review plan").foregroundStyle(Color.signal)}
                            }.font(.subheadline).padding(.vertical,5)
                        }.task(id:(device?.session ?? "")+(repair?.digest ?? "")){
                            if let session=device?.session,let repair,run.mergeBlocked,!repair.busy {
                                _=try? await studio.repairDetail(repair,feed:feed.feed,scope:scope,session:session)
                            }
                        }
                    }
                }.listRowBackground(Color.panel)
            }
        }
        if studio.devices.contains(where:{$0.hasRequests(on:nil,index:index)}){DesktopControlSection(reviewsOnly:true)}
        if !cloud.isEmpty {
            Section("Cloud runs") { ForEach(cloud) { flowRow($0) } }.listRowBackground(Color.panel)
        }
        if !studio.ready.isEmpty {
            Section("Project results") {
                ForEach(studio.ready) { job in
                    NavigationLink { Detail(id:job.id) } label: {
                        VStack(alignment:.leading,spacing:6) {
                            ServiceJobTitle(job:job).font(.headline)
                            Label(job.recovery != nil ? "Compare worker files" : "Check output and approve",systemImage:job.recovery != nil ? "arrow.triangle.branch":"checkmark.shield")
                                .font(.callout).foregroundStyle(Color.signal)
                        }
                    }
                }
            }
        }
    }
    private func flowRow(_ flow:WorkspaceWorkflow)->some View {
        NavigationLink { WorkflowDetail(flow:flow) } label: {
            HStack(spacing:12) {
                if let base=studio.space,let entry=flow.cover(in:base) {
                    ProjectThumbnail(entry:entry,base:base).frame(width:65,height:54).clipShape(RoundedRectangle(cornerRadius:7))
                } else { Image(systemName:"square.stack.3d.up").foregroundStyle(Color.linkBlue) }
                VStack(alignment:.leading,spacing:5) {
                    Text(flow.value.blueprint.title).font(.headline)
                    StageLabel(title:flow.value.stateLabel,tone:flow.value.needsReview ? .orange:.signal)
                }
            }.padding(.vertical,3)
        }
    }
    @ViewBuilder private var recent:some View {
        let devices=studio.devices.filter{!$0.history.isEmpty}
        let workflows=(index?.cloud ?? []).filter { ["approved-queued","applied","discarded","rejected","cancelled"].contains($0.value.gate) }
        if devices.isEmpty && reviewed.isEmpty && workflows.isEmpty && index != nil && studio.deviceCheck != nil {
            ContentUnavailableView("No recent decisions",systemImage:"clock",description:Text("Confirmed Desktop requests and reviewed results will appear here."))
        }
        if let scope=studio.space?.scope,!devices.isEmpty {
            Section("Desktop requests") {
                ForEach(devices) { device in
                    NavigationLink { MacReceiptList(feed:device.feed,scope:scope) } label: {
                        VStack(alignment:.leading,spacing:4) {
                            Label(device.name,systemImage:"desktopcomputer")
                            if let last=device.last { Text(last.message).font(.caption).foregroundStyle(.secondary) }
                        }
                    }
                }
            }
        }
        if !workflows.isEmpty {Section("Cloud decisions") {ForEach(workflows) { flowRow($0) }}}
        if !reviewed.isEmpty {
            Section("Reviewed project results") {
                ForEach(reviewed) { job in
                    NavigationLink { Detail(id:job.id) } label: {
                        VStack(alignment:.leading,spacing:4) {
                            ServiceJobTitle(job:job)
                            Text(job.recovery==nil ? "Approved" : job.statusLabel).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
            }
        }
    }
}

struct DesktopStatusLine:View {
    @EnvironmentObject private var account:AccountCloud
    @EnvironmentObject private var studio:Studio
    private func connectionLabel(_ active:[DesktopDevice])->String {
        if studio.deviceError {return "Status unavailable"}
        if studio.deviceCheck==nil {return "Checking…"}
        if active.isEmpty {
            if studio.devices.contains(where:{!$0.sourceValid}) {return "Checking desktop identity"}
            return account.onlineRunners.isEmpty ? "No desktop online" : "Desktop online · Check local copy"
        }
        return active.count==1 ? active[0].name+" connected" : "\(active.count) desktops connected"
    }
    var body:some View {
        let active=studio.devices.filter(\.connected)
        let pending=active.filter { $0.pendingReviews>0 }
        let label=connectionLabel(active)
        HStack {
            Label("Desktop",systemImage:"desktopcomputer")
            Spacer()
            VStack(alignment:.trailing,spacing:3) {
                Text(label).font(.callout).lineLimit(2).multilineTextAlignment(.trailing)
                    .foregroundStyle(active.isEmpty ? Color.secondary : .signal)
                if !pending.isEmpty {
                    Label(pending.allSatisfy { ($0.tool==nil || $0.tool?.local==true) && ($0.assets?.items.isEmpty ?? true) && ($0.merges?.items.isEmpty ?? true) } ? "Review on desktop" : "Review needed",systemImage:"hand.raised.fill")
                        .font(.caption.bold()).foregroundStyle(.orange)
                }
            }
        }
    }
}

private extension DesktopDevice {
    func hasRequests(on page:Int?,index:ReviewIndex?) -> Bool {
        guard pendingReviews>0 else {return false}
        guard let page else {return pendingReviews>hiddenMergeCount(in:index)}
        let local=(tool?.local==true ? 1:0)+(merges?.local ?? 0)+(assets?.local ?? 0)
        return page==2 ? local>0 : (pendingReviews-hiddenMergeCount(in:index)>local && page==(ready ? 0:1))
    }
}

struct DesktopControlSection: View {
    @EnvironmentObject private var account:AccountCloud
    let reviewsOnly:Bool
    var inboxPage:Int?=nil
    @EnvironmentObject private var studio:Studio
    private func pairedName(_ machine:AccountRunner)->String {
        let copies=machine.copies.filter{$0.live && $0.project==studio.profile?.projectID}
        guard copies.count==1,let feed=copies.first?.feed else{return machine.name}
        return studio.devices.first{$0.feed==feed && $0.connected}?.name ?? machine.name
    }
    var body:some View {
        if !reviewsOnly {
            Section("Account computers") {
                ForEach(account.onlineRunners) { machine in
                    let status=machine.status(for:studio.profile?.projectID ?? "")
                    VStack(alignment:.leading,spacing:6) {
                        Label(pairedName(machine),systemImage:"desktopcomputer").font(.headline)
                        Text(status).foregroundStyle(status=="Connected" ? Color.signal : .orange)
                        if status=="No local copy" {
                            Text("This computer can’t run \(studio.projectName). Connect a local folder to this project on that computer.").font(.callout)
                        }
                        ForEach(machine.copies.filter{$0.live}) { item in
                            HStack {
                                Text(account.title(item.project))
                                Spacer()
                                Text(item.running.map { $0 > 0 ? "\($0) running" : item.auto==true ? "Auto" : "Ready" } ?? "Status unavailable").font(.caption).foregroundStyle(Color.quiet)
                            }
                            if let owner=account.owner {
                                AutomationHold(machine:machine.id,project:item.project,owner:owner)
                            }
                        }
                    }.padding(.vertical,4)
                }
                Button("Refresh connections") {Task{try? await account.loadRunners();await studio.pollDesktops()}}
            }
            if studio.devices.contains(where:{!$0.online}) {
                DisclosureGroup("Previous project connections") {
                    ForEach(studio.devices.filter{!$0.online}) { device in
                        NavigationLink(device.name) {SyncedSettings(initial:device.feed)}
                        if !device.history.isEmpty {
                            NavigationLink("Recent requests") {MacReceiptList(feed:device.id,scope:studio.space?.scope ?? "")}
                        }
                    }
                }
            }
        }
        Section {
            if !studio.devices.contains(where: \.online) && !reviewsOnly {
                DesktopStatusLine()
                Text("Choose a computer with a local copy. An online desktop can work on several projects while you use another workspace.")
                    .font(.callout).foregroundStyle(.secondary)
                Button("Check connection") { Task { await studio.pollDesktops() } }
            }
            ForEach(studio.devices.filter { reviewsOnly ? $0.hasRequests(on:inboxPage,index:studio.verifiedReviews) : $0.online }) { device in
                VStack(alignment:.leading,spacing:8) {
                    Label(device.name,systemImage:"desktopcomputer").font(.headline)
                    if !reviewsOnly,let features=device.workflowFeatures {
                        Text(features).font(.caption).foregroundStyle(.secondary)
                            .accessibilityLabel("Supported features, "+features)
                    }
                    if !reviewsOnly,device.sourceValid { NavigationLink { SyncedSettings(initial:device.feed) } label: {Label("Desktop settings",systemImage:"gearshape")} }
                    HStack(spacing:6) {
                        Circle().fill(device.connected ? Color.signal : Color.secondary).frame(width:8,height:8)
                        Text(!device.sourceValid ? "Identity unavailable" : device.connected ? "Connected" : "Offline")
                        Text("· Last seen "+(Date().addingTimeInterval(-Double(device.age))).formatted(.relative(presentation:.numeric)))
                            .foregroundStyle(.secondary)
                    }.font(.caption)
                    if device.sourceValid,let last=device.last { Text(last.message).font(.callout) }
                }.padding(.vertical,4)
                if !reviewsOnly {
                    let sources=studio.workflowSources
                    ForEach(studio.runningDesktops.filter{$0.feed==device.feed}) { progress in
                        NavigationLink { LiveRunView(initial:progress.row) } label: {
                            VStack(alignment:.leading,spacing:4) {
                                Text(progress.row.title).font(.callout.weight(.medium))
                                Text(sources.visibility(progress.row).label(progress.row)).font(.caption).foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                if !reviewsOnly && device.sourceValid && !device.history.isEmpty {
                    NavigationLink {
                        MacReceiptList(feed:device.id,scope:studio.space?.scope ?? "")
                    } label: { Label("Recent requests",systemImage:"clock.arrow.circlepath") }
                }
                if device.sourceValid,let scope=studio.space?.scope {
                    if let merges=device.merges {
                        ForEach(inboxPage==2 ? [] : device.reviewOffers(in:studio.verifiedReviews)){offer in
                            NavigationLink {
                                MacMergeReview(feed:device.feed,scope:scope,session:device.session ?? "",offer:offer)
                                    .id(scope+device.feed+(device.session ?? "")+offer.digest)
                            } label:{
                                VStack(alignment:.leading,spacing:5) {
                                    Label("Review merge",systemImage:"arrow.triangle.merge").foregroundStyle(.orange)
                                    Text(studio.verifiedReviews?.desktop.first{$0.feed==device.feed}?.items.first{$0.id==offer.id}?.displayTitle ?? offer.id).font(.callout.bold())
                                    Text("Inspect changes before merging on this desktop.").font(.caption).foregroundStyle(.secondary)
                                }
                            }
                        }
                        if merges.local>0 && (inboxPage==nil || inboxPage==2) {
                            let runs=device.unofferedMerges(in:studio.verifiedReviews)
                            ForEach(runs){run in
                                NavigationLink {
                                    List { WorkflowMergeChecks(run:run,feed:device.feed,scope:scope) }
                                        .scrollContentBackground(.hidden).background(Color.ink)
                                        .navigationTitle("Merge review").navigationBarTitleDisplayMode(.inline)
                                } label:{
                                    VStack(alignment:.leading,spacing:6){
                                        Text(run.displayTitle).font(.headline)
                                        Label("View checks and next steps",systemImage:"checklist").foregroundStyle(Color.linkBlue)
                                    }.padding(.vertical,4)
                                }
                            }
                            if runs.count<merges.local {
                                Button {
                                    Task {await studio.sync();await studio.refreshReviewIndex();await studio.pollDesktops()}
                                } label:{Label("Refresh missing merge details (\(merges.local-runs.count))",systemImage:"arrow.clockwise")}
                            }
                        }
                    }
                    if let assets=device.assets {
                        ForEach(inboxPage==2 ? [] : assets.items) { asset in
                            if let detail=asset.detail {
                                NavigationLink {
                                    MacAssetReview(feed:device.feed,scope:scope,session:device.session ?? "",asset:asset,detail:detail)
                                } label: {
                                    VStack(alignment:.leading,spacing:5) {
                                        Label("Review "+detail.kindTitle,systemImage:"square.stack.3d.up").foregroundStyle(.orange)
                                        Text(detail.assetId ?? (detail.files[0].path as NSString).lastPathComponent).font(.callout.bold())
                                        Text(detail.role+" · Revision "+String(detail.revision)).font(.caption).foregroundStyle(.secondary)
                                    }
                                }
                            }
                        }
                        if assets.local>0 && (inboxPage==nil || inboxPage==2) {
                            Label("\(assets.local) asset reviews need the desktop. The files are missing, sensitive, too large, or require a local decision.",systemImage:"lock.shield")
                                .font(.callout).foregroundStyle(.orange)
                        }
                    }
                    if let prompt=device.tool,inboxPage==nil || (prompt.local==true)==(inboxPage==2) {
                        if prompt.local==true {
                            Label("A tool needs review on the desktop. Its complete arguments can’t be shown here.",systemImage:"lock.shield")
                                .font(.callout).foregroundStyle(.orange)
                        } else {
                            NavigationLink {
                                DesktopToolReview(feed:device.feed,scope:scope,session:device.session ?? "",prompt:prompt)
                            } label: {
                                VStack(alignment:.leading,spacing:5) {
                                    Label("Review tool request",systemImage:"hand.raised.fill").foregroundStyle(.orange)
                                    Text(prompt.title).font(.caption).lineLimit(2)
                                }
                            }
                        }
                    }
                    if !reviewsOnly { NavigationLink {
                        DesktopBrief(feed:device.id,scope:scope,name:device.name)
                    } label: { Label("Start workflow on this desktop",systemImage:"play.circle") }
                    .disabled(!device.ready) }
                }
            }
        } header: { Text("Paired desktops") } footer: {
            Text("MAGS relays requests through your signed-in workspace. The selected desktop runs Codex with its own project and tools. Cloud tasks still run when the desktop is offline.")
        }
    }
}

private struct MacReceiptList: View {
    @EnvironmentObject private var studio:Studio
    let feed,scope:String
    var body:some View {
        List {
            if studio.space?.scope==scope,let device=studio.devices.first(where:{$0.feed==feed}) {
                Section {
                    ForEach(device.history) { item in
                        VStack(alignment:.leading,spacing:6) {
                            HStack {
                                Image(systemName:item.state=="started" ? "checkmark.circle.fill" : item.state=="queued" ? "clock" : "exclamationmark.circle")
                                    .foregroundStyle(item.state=="started" ? Color.signal : Color.orange)
                                Text(item.action).font(.headline)
                                Spacer()
                                Text(String(item.id.prefix(6))).font(.caption.monospaced()).foregroundStyle(.secondary)
                            }
                            Text(item.message).font(.callout)
                            if let stamp=item.created {
                                Text(Date(timeIntervalSince1970:Double(stamp)/1000).formatted(date:.abbreviated,time:.standard))
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                        }.padding(.vertical,5)
                    }
                } header: { Text(device.name) } footer: {
                    Text("Up to eight requests from the past week. A confirmation means the desktop received your decision. Check Live workflows for task results.")
                }
                NavigationLink("Runs and activity") { RunsHome() }
            } else {
                ContentUnavailableView("Desktop history unavailable",systemImage:"desktopcomputer",description:Text("Open the same workspace and pull down to refresh."))
            }
        }
        .navigationTitle("Recent requests")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await studio.pollDesktops() }
    }
}

struct DesktopReceiptLine: View {
    let receipt:DesktopDevice.Receipt
    let device:DesktopDevice?
    var body:some View {
        let result=device?.confirmed(receipt) ?? receipt
        VStack(alignment:.leading,spacing:5) {
            Text(result.message)
            Text("Request "+String(result.id.prefix(6))).font(.caption.monospaced()).foregroundStyle(.secondary)
            if result.state=="queued" && device?.connected != true {
                Text("The desktop is offline or status is unavailable. Check Recent requests before resending.").font(.caption).foregroundStyle(.orange)
            }
        }
    }
}

private struct DesktopBrief:View {
    @EnvironmentObject private var studio:Studio
    @Environment(\.scenePhase) private var scenePhase
    let feed,scope,name:String
    @State private var prompt=""
    @State private var confirm=false
    @State private var sending=false
    @State private var message:String?
    @State private var receipt:DesktopDevice.Receipt?
    @State private var phoneStatus:PhoneWorkflowBrief.Status?
    @State private var statusIntent:String?
    @State private var statusDelayed=false
    @State private var refreshing=false
    @State private var replacingIntent:String?
    private var statusPollKey:String? {
        scenePhase == .active && studio.space?.scope==scope ? statusIntent : nil
    }
    @State private var ticket=UUID()
    private var device:DesktopDevice? { studio.space?.scope==scope ? studio.devices.first(where:{$0.id==feed}):nil }
    private var valid:Bool { !prompt.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty && prompt.utf8.count<=8192 }
    var body:some View {
        Form {
            Section("Run on") {
                Label(name,systemImage:"desktopcomputer")
                Text(studio.space?.scope==scope ? studio.workspaceName : "Workspace changed")
                Text(device?.connected==true ? "Connected through MAGS" : "Desktop unavailable").foregroundStyle(.secondary)
            }
            Section {
                TextField("Describe a feature, desired behavior and checks…",text:$prompt,axis:.vertical)
                    .lineLimit(5...14).disabled(sending || receipt != nil || phoneStatus?.state.terminal == true)
                    .onChange(of:prompt) { _,_ in ticket=UUID();message=nil }
                if prompt.utf8.count>8192 { Text("Shorten the brief to 8 KB.").foregroundStyle(.orange) }
            } header: { Text("Feature brief") } footer: {
                Text("The desktop drafts a blueprint and runs its review. You can approve it here before implementation starts.")
            }
            if let phoneStatus {
                Section {
                    Text(phoneStatus.state.description)
                    if let ticket=phoneStatus.ticket {
                        Text("Request "+String(ticket.prefix(6))).font(.caption.monospaced()).foregroundStyle(.secondary)
                    }
                    if statusDelayed { Text("Showing the last verified status.").font(.caption).foregroundStyle(.secondary) }
                    if let idea=phoneStatus.idea,let row=studio.liveDesktop?.first(where:{
                        $0.id==WorkflowSource.key(for:feed)+"/"+idea && studio.detailContext($0) != nil
                    }) {
                        NavigationLink("Open workflow") { LiveRunView(initial:row) }
                    } else if phoneStatus.confirmed != nil {
                        NavigationLink("Live workflows and agent output") { LiveWorkflows() }
                    }
                    Button("Refresh status",systemImage:"arrow.clockwise") {
                        Task { await refreshPhoneStatus() }
                    }.disabled(refreshing)
                    if phoneStatus.state.canStartAnother {
                        Button("Start another brief",systemImage:"plus") {
                            replacingIntent=statusIntent
                            statusIntent=nil
                            self.phoneStatus=nil
                            receipt=nil
                            statusDelayed=false
                            prompt=""
                            ticket=UUID()
                            message=nil
                        }.disabled(device?.ready != true)
                    }
                }
            } else if let receipt {
                Section {
                    DesktopReceiptLine(receipt:receipt,device:device)
                    if statusDelayed { Text("Live status is temporarily unavailable.").font(.caption).foregroundStyle(.secondary) }
                    NavigationLink("Live workflows and agent output") { LiveWorkflows() }
                }
            }
            if receipt==nil && phoneStatus?.confirmed==nil && phoneStatus?.state.terminal != true {
                Button("Start planning on desktop") { confirm=true }
                    .disabled(!valid || sending || device?.ready != true)
                    .confirmationDialog("Start planning on "+name+"?",isPresented:$confirm,titleVisibility:.visible) {
                        Button("Send to desktop") { Task { await send() } }
                    } message: { Text("Uses Codex on this desktop in "+studio.workspaceName+".") }
            }
            if sending { ProgressView("Sending brief to the desktop…") }
            if let message { Text(message).foregroundStyle(.orange) }
        }
        .task {
            guard studio.space?.scope==scope,prompt.isEmpty else{return}
            do {
                if let saved=try studio.savedPhoneWorkflow(feed:feed) {
                    if saved.confirmed==nil {prompt=saved.brief.prompt}
                    receipt=saved.receipt
                    phoneStatus=saved.observed
                    statusDelayed=saved.observed != nil
                    statusIntent=saved.brief.intent
                }
            } catch {message="Couldn’t open the saved brief. Reopen this workspace and try again."}
        }
        .task(id:statusPollKey) {
            guard statusPollKey != nil else{return}
            while !Task.isCancelled {
                await refreshPhoneStatus()
                guard phoneStatus?.state.terminal != true else{return}
                do {
                    let interval=phoneStatus?.state == .planningClaimed || statusDelayed ? 30 : 15
                    try await Task.sleep(for:.seconds(interval))
                } catch {return}
            }
        }
        .navigationTitle("New desktop workflow")
        .navigationBarTitleDisplayMode(.inline)
    }
    private func refreshPhoneStatus() async {
        guard !refreshing,let intent=statusIntent,statusPollKey==intent else{return}
        refreshing=true
        defer {refreshing=false}
        do {
            let observed=try await studio.checkPhoneWorkflow(feed:feed,intent:intent)
            guard !Task.isCancelled,statusPollKey==intent else{return}
            // An incomplete restore may omit a previously verified row.
            // Hold the most recent durable observation until it is readable.
            if observed.state == .unverified && (receipt != nil || phoneStatus?.ticket != nil) {
                statusDelayed=true
                return
            }
            phoneStatus=observed
            statusDelayed=false
            if let saved=try studio.savedPhoneWorkflow(feed:feed) {receipt=saved.receipt ?? receipt}
        } catch {
            if !Task.isCancelled {statusDelayed=true}
        }
    }
    private func send() async {
        guard !sending,receipt==nil,let selected=device,selected.ready,valid,let base=studio.space,base.scope==scope else { return }
        sending=true
        defer { sending=false }
        do {
            receipt=try await studio.sendDesktopBrief(prompt,id:ticket,device:selected,in:base,replacingIntent:replacingIntent)
            replacingIntent=nil
            message=nil
        } catch let conflict as ActionConflict {
            message=studio.conflictMessage(conflict,feed:selected.feed,ticket:ticket)
        } catch Issue.busy {
            if let saved=try? studio.savedPhoneWorkflow(feed:feed) {prompt=saved.brief.prompt}
            message="A brief is already saved for this desktop. Review it and send the same brief to check for confirmation."
        } catch Issue.conflict {
            message="The desktop, project policy or intake slot changed. Check the desktop connection and retry the same brief."
        } catch Issue.stale {
            message="The workspace or desktop session changed. Refresh before checking the saved brief."
        } catch let error as Issue { message=error.localizedDescription }
          catch { message="Couldn’t verify delivery. Try the same brief again to check the original request." }
        if let saved=try? studio.savedPhoneWorkflow(feed:feed) {statusIntent=saved.brief.intent}
        await refreshPhoneStatus()
        await studio.pollDesktops()
    }
}

private struct DesktopToolReview:View {
    @EnvironmentObject private var studio:Studio
    @Environment(\.scenePhase) private var phase
    let feed,scope,session:String
    let prompt:DesktopDevice.ToolPrompt
    @State private var choice:DesktopDecision?
    @State private var ticket=UUID()
    @State private var sending=false
    @State private var outcome:DesktopDevice.Receipt?
    @State private var message:String?
    private var device:DesktopDevice? {
        studio.space?.scope==scope ? studio.devices.first { $0.id==feed && $0.session==session } : nil
    }
    private var available:Bool { device?.ready==true && device?.tool==prompt && phase == .active }
    var body:some View {
        List {
            Section {
                Label(device?.name ?? "Desktop disconnected",systemImage:"desktopcomputer")
                if let reply=outcome {
                    DesktopReceiptLine(receipt:reply,device:device)
                } else if device?.tool != prompt {
                    Label("This call was answered, changed or closed. Return to Runs to check the latest request.",systemImage:"clock")
                } else if device?.ready != true {
                    ProgressView("Waiting for the desktop to confirm its previous request…")
                }
            } header: { Text("One-time permission") }
            if phase == .active,let text=prompt.body,device?.tool==prompt && outcome==nil {
                Section {
                    Text(verbatim:text).font(.system(.callout,design:.monospaced))
                        .textSelection(.enabled).privacySensitive()
                } header: { Text("Tool and arguments") } footer: {
                    Text("Review the whole request. This call can edit your project, run code or use provider credits. Your saved permissions stay the same.")
                }
                Section {
                    Button { choice = .allowTool } label: { Label("Allow once",systemImage:"checkmark.circle") }
                    Button("Decline",role:.destructive) { choice = .declineTool }
                }.disabled(sending || !available)
            }
            if let message { Text(message).foregroundStyle(.orange) }
        }
        .navigationTitle("Review tool")
        .confirmationDialog(choice == .allowTool ? "Allow this call once?" : "Decline this call?",
            isPresented:Binding(get:{choice != nil},set:{ if !$0 { choice=nil } }),titleVisibility:.visible,presenting:choice) { action in
            Button(action == .allowTool ? "Allow once" : "Decline",role:action == .allowTool ? nil : .destructive) {
                Task { await decide(action) }
            }
        } message: { _ in Text(prompt.title+" on "+(device?.name ?? "the paired desktop")) }
    }
    private func decide(_ action:DesktopDecision) async {
        guard available,!sending,outcome==nil,let base=studio.space,let selected=device else { return }
        sending=true
        defer { sending=false }
        do {
            let api=try await studio.client()
            guard available,studio.space?.scope==scope else { throw Issue.stale }
            outcome=try await api.runOnDesktop(selected,in:base,id:ticket,decision:action,tool:prompt)
            message=nil
        } catch let conflict as ActionConflict {
            message=studio.conflictMessage(conflict,feed:feed,ticket:ticket)
        } catch { message="Couldn’t confirm the decision. Check the desktop status before trying again." }
        await studio.pollDesktops()
    }
}

struct PendingPhoneDecision:View {
    let identity:DecisionIdentity
    let device:DesktopDevice?
    var body:some View {
        if let saved=identity.receipt(in:device) {
            DesktopReceiptLine(receipt:saved,device:device)
        } else {
            Label("Confirmation pending. Check this desktop’s requests before taking further action.",systemImage:"clock")
                .foregroundStyle(.orange)
        }
        NavigationLink { MacReceiptList(feed:identity.feed,scope:identity.scope) } label:{
            Label("Recent requests",systemImage:"clock.arrow.circlepath")
        }
    }
}

struct PlanInspector:View {
    let run:DesktopActivity.Run
    let plan:DesktopCard
    let feed,scope:String
    @EnvironmentObject private var s:Studio
    @State private var page=0
    var body:some View {
        List {
            VStack(alignment:.leading,spacing:9) {
                Text(run.displayTitle).font(.largeTitle.bold())
                Label(s.shortDeviceName(feed)+" · Plan ready",systemImage:"desktopcomputer").foregroundStyle(Color.quiet)
                EditorStrip(labels:["Plan","Activity","Files"],index:$page)
            }.listRowSeparator(.hidden)
            if page==0 { DesktopReview(run:run,plan:plan,feed:feed,scope:scope) }
            else if page==1 {
                if let item=s.desktopProgress.first(where:{$0.id=="mac-"+feed+"/"+run.id}) {
                    NavigationLink {LiveRunView(initial:item.row)} label:{Label("View activity",systemImage:"point.3.connected.trianglepath.dotted")}
                }
                Text("Latest update").font(.headline)
                Text(Date(timeIntervalSince1970:Double(run.updated)/1000),style:.relative)
            } else {
                Text("Implementation starts after approval.").foregroundStyle(Color.quiet)
                NavigationLink {RepositoryPanel(scope:scope,initialView:"compare")} label:{Label("Compare project branches",systemImage:"arrow.triangle.branch")}
            }
        }.listStyle(.plain).navigationBarTitleDisplayMode(.inline)
            .toolbar {ToolbarItem(placement:.principal){ProjectSwitcherLabel(compact:true)};ToolbarItem(placement:.topBarTrailing){ProjectMenu()}}
            .workInspector()
    }
}

struct DesktopReview: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    @EnvironmentObject private var studio:Studio
    let run:DesktopActivity.Run
    let plan:DesktopCard
    let feed,scope:String
    @State private var revising=false
    @State private var choice:DesktopDecision?
    @State private var feedback=""
    private var validNote:Bool {
        let note=feedback.trimmingCharacters(in:.whitespacesAndNewlines)
        return !note.isEmpty && note.utf8.count<=4000 && !note.contains("\0")
    }
    @State private var sending=false
    @State private var message:String?
    @State private var ticket=UUID()
    @State private var receipt:DesktopDevice.Receipt?
    private var device:DesktopDevice? { studio.space?.scope==scope ? studio.devices.first(where:{$0.id==feed}):nil }
    private var matches:Bool {studio.verifiedReviews?.containsPlan(run,feed:feed,scope:scope)==true}
    private var identity:DecisionIdentity {
        DecisionIdentity(scope:scope,feed:feed,idea:run.id,kind:"plan",digest:Data((run.review ?? "").utf8).digest)
    }
    var body:some View {
        Section {
            Text(plan.card.summary).textSelection(.enabled)
            ForEach(Array(plan.card.tasks.enumerated()),id:\.offset) { index,step in
                DisclosureGroup {
                    Text(step.detail).font(.callout).textSelection(.enabled)
                    if !step.deps.isEmpty { Text("After "+step.deps.map{key in plan.card.tasks.first{$0.id==key}?.title ?? key}.joined(separator:", ")).font(.subheadline) }
                } label:{
                    HStack(spacing:14) {
                        Text(String(index+1)).font(.subheadline.bold()).frame(width:32,height:32).overlay(Circle().stroke(Color.primary))
                        VStack(alignment:.leading,spacing:4) {
                            Text(step.title).font(.headline)
                            Text(step.role).font(.subheadline).foregroundStyle(Color.quiet)
                        }
                    }.padding(.vertical,2)
                }.listRowInsets(EdgeInsets(top:7,leading:18,bottom:7,trailing:18))
            }
            ForEach(plan.card.constraints ?? [],id:\.self) { Text($0) }
            ForEach(plan.card.risks ?? [],id:\.self) { Label($0,systemImage:"exclamationmark.triangle") }
        }
        Section {
            if let receipt {
                DesktopReceiptLine(receipt:receipt,device:device)
            } else if identity.pending(on:device) {
                PendingPhoneDecision(identity:identity,device:device)
            } else if !matches {
                Label("Checking the current plan. If the draft changed, return to Review and open its latest version.",systemImage:"arrow.triangle.2.circlepath")
                    .foregroundStyle(.orange)
            } else if let device, device.connected {
                if !device.ready { ProgressView("Waiting for the desktop to confirm its previous request…") }
                Button("Approve plan on desktop") { choice = .approve }.buttonStyle(EditorButton(primary:true))
                    .disabled(sending || !device.ready || !feedback.isEmpty)
                if device.supportsReview {
                    DisclosureGroup("Request changes or reject",isExpanded:$revising) {
                        TextField("What should change, or why are you rejecting it?",text:$feedback,axis:.vertical)
                            .lineLimit(3...12).disabled(sending)
                            .onChange(of:feedback) { _,_ in ticket=UUID();message=nil }
                        if !feedback.isEmpty {
                            Text(validNote ? "Clear the note to approve this version." : "Enter a reason up to 4,000 bytes.")
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        Button("Request revised plan") { choice = .revise }.disabled(sending || !device.ready || !validNote)
                        Button("Reject plan",role:.destructive) { choice = .reject }.disabled(sending || !device.ready || !validNote)
                    }
                } else {
                    Text("Update MAGS and reconnect the desktop to request revisions here.").font(.caption).foregroundStyle(.secondary)
                }
            } else { Text("Reconnect this desktop to approve the plan.").foregroundStyle(.secondary) }
            if let message { Text(message).foregroundStyle(.orange) }
        }
        .confirmationDialog(choice == .approve ? "Approve this plan?" : choice == .revise ? "Send feedback to the desktop?" : "Reject this plan?",
            isPresented:Binding(get:{choice != nil},set:{if !$0 { choice=nil }}),titleVisibility:.visible,presenting:choice) { action in
            Button(action == .approve ? "Approve plan" : action == .revise ? "Request revision" : "Reject plan",role:action == .reject ? .destructive : nil) {
                Task { await decide(action) }
            }
        } message: { action in
            Text(action == .approve ? "Tasks can start after any required service registration and dependency checks. Work uses the desktop’s last commit. Uncommitted edits aren’t included. Merge review stays separate." :
                action == .revise ? "The desktop will revise the blueprint and wait for approval again." : "The desktop will close this blueprint without starting its tasks.")
        }
        Section {
            if let review=run.review {
                DisclosureGroup("Complete blueprint") {
                    Text(pretty(review)).font(.system(.caption,design:.monospaced)).textSelection(.enabled)
                }
            }
            NavigationLink("Dependency graph") {
                List { StoredTaskGraph(nodes:plan.card.tasks.map { task in
                    LiveNode(id:task.id,title:task.title,role:task.role,status:"planned",deps:task.deps,summary:task.detail)
                }) }.navigationTitle("Dependencies").workInspector()
            }
        }
    }
    private func pretty(_ text:String)->String {
        guard let object=try? JSONSerialization.jsonObject(with:Data(text.utf8)),
              let data=try? JSONSerialization.data(withJSONObject:object,options:[.prettyPrinted,.sortedKeys]) else { return text }
        return String(decoding:data,as:UTF8.self)
    }
    private func decide(_ action:DesktopDecision) async {
        guard !sending,receipt==nil,matches,let selected=device,selected.ready,let base=studio.space,base.scope==scope else { return }
        let visit=studio.desktopReviewVisit,request=ticket,note=feedback
        sending=true
        defer { sending=false }
        do {
            let api=try await studio.client()
            guard matches,let host=studio.reviewHost(selected,base:base,visit:visit) else{throw Issue.stale}
            receipt=try await api.runOnDesktop(host,in:base,id:request,approve:run,decision:action,feedback:note) { [self] in
                guard sending,receipt==nil,ticket==request,feedback==note,matches,
                      let live=studio.reviewHost(selected,base:base,visit:visit) else{return false}
                return identity.reserve(request,action:action,on:live)
            }
            message=nil
        } catch let conflict as ActionConflict {
            guard let text=studio.conflictMessage(conflict,feed:feed,ticket:ticket),conflict.operation==action.rawValue else{return}
            identity.releaseRejected(ticket,action:action)
            message=text
        } catch {
            message=identity.pending(on:device) ? "Couldn’t confirm this decision. Check the latest plan and desktop status."
                : "Decision held before sending. "+error.localizedDescription
        }
        await studio.pollDesktops()
    }
}

// The desktop owns the pending decision. Project checkpoints only supply preview
// bytes. An import requires the same live offer and a verified complete set.

private struct MergeCheckRows:View {
    let rows:[MergeCheck]
    private var problems:[MergeCheck] {rows.filter{$0.state == .blocked || $0.state == .warning}}
    private var others:[MergeCheck] {rows.filter{$0.state != .blocked && $0.state != .warning}}
    var body:some View {
        ForEach(rows.flatMap{$0.stages ?? []}) {stage in
            HStack {
                Image(systemName:stage.state == .passed ? "checkmark.square":stage.state == .warning ? "clock":"pause.rectangle")
                    .foregroundStyle(stage.state == .passed ? Color.signal:.linkBlue)
                Text(stage.name).font(.body.weight(.medium))
                Spacer()
                Text(stage.state == .passed ? "Passed":stage.state == .blocked ? "Blocked":"\(stage.deferred) deferred")
                    .foregroundStyle(stage.state == .passed ? Color.primary:.caution)
            }.frame(minHeight:44).accessibilityElement(children:.combine)
        }
        ForEach(problems+others) { check in
            VStack(alignment:.leading,spacing:6) {
                ViewThatFits(in:.horizontal) {
                    HStack { Text(check.gate.title); Spacer(); result(check) }
                    VStack(alignment:.leading,spacing:3) { Text(check.gate.title); result(check) }
                }
                if check.state == .blocked {
                    Text(check.gate.suggestion).font(.footnote).foregroundStyle(.secondary)
                } else if check.gate == .integration && check.state == .warning {
                    Text("These checks need another runner or device. You can continue. Review the deferred checks in the desktop verification log.")
                        .font(.footnote).foregroundStyle(.secondary)
                }
            }.accessibilityElement(children:.combine)
        }
    }
    @ViewBuilder private func result(_ check:MergeCheck)->some View {
        let extra=check.count>1 ? " · "+String(check.count) : ""
        switch check.state {
        case .passed:Label("Passed",systemImage:"checkmark.circle.fill").foregroundStyle(Color.signal)
        case .blocked:Label("Blocked"+extra,systemImage:"xmark.octagon.fill").foregroundStyle(.red)
        case .warning:
            if check.gate == .integration {
                Label("\(check.count) deferred",systemImage:"clock").foregroundStyle(.orange)
            } else {
                Label("Warning"+extra,systemImage:"exclamationmark.triangle.fill").foregroundStyle(.orange)
            }
        case .skipped:Label("Skipped",systemImage:"minus.circle").foregroundStyle(.secondary)
        case .unavailable:Label("No result",systemImage:"questionmark.circle").foregroundStyle(.secondary)
        }
    }
}

private struct MergeRecovery:View {
    #if DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE
    @EnvironmentObject private var simulator:MergeSimulator
    #endif
    @EnvironmentObject private var studio:Studio
    let feed,scope,idea:String
    let paused:Bool
    @State private var detail:RepairDetail?
    @State private var loaded=""
    @State private var status=""
    @State private var submitting=false
    @State private var approval:RepairConfirmation?
    @State private var showApproval=false
    @State private var destination=""
    @State private var advice=""
    @State private var cloudJob=""
    @State private var expanded=""
    @State private var showAll=false
    @State private var showOptions=false
    @State private var search=""
    @State private var previousSnapshot=""
    @State private var editingFeedback=false
    @State private var feedback=""
    @State private var feedbackRevision=""
    @State private var unchanged=false
    @State private var reload=0
    @State private var selections=[Int:String]()
    @State private var priorCheck:(ticket:UUID,message:String)?
    let refreshNumber:Int
    private var host:DesktopDevice? {
        studio.space?.scope==scope ? studio.devices.first{$0.feed==feed}:nil
    }
    private var offer:RepairOffer? {host?.repairs?.first{$0.id==idea && $0.stage != "advice"}}
    private var verified:RepairDetail? {loaded==revision ? detail:nil}
    private var request:Studio.RepairRequest? {studio.repairRequests[feed+"/"+idea]}
    private var target:String {destination.isEmpty ? feed:destination}
    private var peers:[DesktopDevice] {studio.devices.filter{$0.connected && $0.feed != feed && $0.repairs != nil}}
    private var revision:String { [scope,feed,idea,host?.session ?? "",offer?.digest ?? ""].joined(separator:"|") }
    private var cloudDraft:Draft?{
        guard let v=verified,let base=studio.space,base.scope==scope,let profile=studio.profile,
              let draft=try? v.consultation(in:base,profile:profile),profile.permits(draft) else{return nil}
        return draft
    }
    private var confirmation:RepairConfirmation? {
        guard let offer,let host,let base=studio.space,base.scope==scope else{return nil}
        return RepairConfirmation(offer,on:host,in:base,index:studio.verifiedReviews)
    }
    private var pendingApply:DecisionIdentity? {
        guard let offer,offer.stage=="review" else{return nil}
        let sent=studio.repairDecision(offer,feed:feed,scope:scope)
        return sent.pending(on:host) ? sent:nil
    }
    private var canSend:Bool {
        !paused && pendingApply==nil && host?.ready==true && !submitting && offer?.busy==false &&
        offer?.stage != "passed" && request?.pending != true && verified != nil
    }
    var body:some View {
        Group {
            if paused {
                Label("Resume the run to review this merge.",systemImage:"pause.circle")
            } else if studio.deviceError {
                Label("Couldn’t reach the service. Refresh to reconnect.",systemImage:"wifi.exclamationmark")
            } else if host?.connected != true {
                Label("Waiting for the owning desktop to reconnect. Your work is saved.",systemImage:"desktopcomputer.trianglebadge.exclamationmark")
            } else if let request,request.pending {
                progress(offer?.stage=="checking" ? (verified?.validation?.last ?? "Checking the merge…"):offer?.stage=="working" && request.receipt?.state != "started" ? "Review in progress…":request.progress, since:request.sent)
                if let priorCheck,priorCheck.ticket==request.id,request.session==host?.session {
                    Text("Previous check · "+priorCheck.message).font(.footnote).foregroundStyle(Color.quiet).textSelection(.enabled)
                }
            } else if submitting {
                progress("Sending to cloud…")
            } else if let o=offer,o.busy || o.stage=="passed" {
                progress(verified?.validation?.last ?? o.inboxLabel)
            } else if let v=verified,let o=offer {
                Group { verifiedActions(v,o) }
                    #if DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE
                    .onAppear {
                        if simulator.claimSummary() { Task { await exerciseRepair() } }
                    }
                    #endif
            } else if offer != nil && loaded != revision {
                progress("Reading the comparison…")
            } else if offer != nil {
                Button("Couldn’t verify the comparison. Try again"){reload+=1}
            } else {
                Text("Waiting for a repair option from this desktop. Keep MAGS open and check its connection.").font(.footnote)
            }
        }
        .task(id:revision+"|"+String(reload)+"|"+String(refreshNumber)+"|"+String(host?.connected==true)){await load()}
        .task(id:peerKey+revision+target){await loadAdvice()}
        .onChange(of:revision){_,_ in
            approval=nil;showApproval=false;showAll=false;search="";showOptions=false
            selections.removeAll();editingFeedback=false;destination=""
            if cloudJob.isEmpty { status="" }
        }
    }
    @ViewBuilder private func verifiedActions(_ v:RepairDetail,_ o:RepairOffer)->some View {
        if let reason=v.diagnostic {
            VStack(alignment:.leading,spacing:6) {
                Text(verbatim:reason).font(.subheadline).textSelection(.enabled)
                ForEach((v.validation ?? []).filter{!$0.isEmpty && $0 != reason},id:\.self) {line in
                    Text(verbatim:line).font(.footnote).foregroundStyle(.secondary).textSelection(.enabled)
                }
            }
        } else {summary(v)}
        if let error=request?.error,request?.original==o.digest {Label(error,systemImage:"exclamationmark.circle").font(.footnote).foregroundStyle(.orange)}
        if host?.ready != true {progress("Waiting for the desktop to finish its last request…")}
        if !status.isEmpty {Text(status).font(.footnote)}
        if !advice.isEmpty {Text(advice).font(.footnote)}
        if v.showsRepairOptions {
            if v.composer==true && !v.files.isEmpty && !["archive","owner","resolve"].contains(v.agent) {
                askAgent(v)
            }
            controls(v,o)
        } else {
            Button {send(v.primaryAction,expected:o)} label:{
                Label("Recheck after resolving",systemImage:"arrow.triangle.2.circlepath")
            }.buttonStyle(EditorButton(primary:true)).disabled(!canSend)
            Text("Fix the reported issue on the owning desktop first. Rechecking keeps completed tasks and runs the merge checks again.")
                .font(.caption).foregroundStyle(Color.quiet)
            if let backup=v.backup {Text("Saved Git backup\n"+backup).font(.caption.monospaced()).textSelection(.enabled)}
        }
    }
    private func progress(_ message:String,since:Date?=nil)->some View {
        HStack(spacing:12){
            ProgressView().tint(.linkBlue)
            VStack(alignment:.leading,spacing:4){
                HStack {
                    Text(message).font(.subheadline.weight(.semibold))
                    if let since {Text(since,style:.timer).font(.caption.monospacedDigit()).foregroundStyle(Color.quiet).fixedSize()}
                }
                Text("You can leave this screen. Completed tasks stay saved.").font(.caption).foregroundStyle(Color.quiet)
            }
        }.accessibilityElement(children:.combine).accessibilityAddTraits(.updatesFrequently)
    }
    private func summary(_ v:RepairDetail)->some View {
        VStack(alignment:.leading,spacing:8) {
            if let proposal=v.draft {
                Label(v.agent=="question" ? "Question from the agent":proposal.userSelection==true ? "Review your choices":"Draft ready",systemImage:v.agent=="question" ? "bubble.left.and.bubble.right":"checkmark.circle.fill")
                    .font(.subheadline.bold()).foregroundStyle(v.agent=="question" ? Color.linkBlue:Color.signal)
                Text(verbatim:proposal.summary).font(.subheadline).textSelection(.enabled)
                if !proposal.question.isEmpty {Text(verbatim:proposal.question).font(.headline)}
                if v.advice.contains("revisionFailed") {Label("The agent couldn’t revise this proposal. You’re still viewing the previous version.",systemImage:"exclamationmark.circle").foregroundStyle(.orange)}
            }else if v.agent=="desktop" {
                Label("Needs desktop attention",systemImage:"desktopcomputer").foregroundStyle(.orange)
            }else if v.stage=="manual" {
                Label("Agent review complete",systemImage:"checkmark.circle.fill").font(.subheadline.weight(.semibold)).foregroundStyle(Color.signal)
            }
            if v.missingConflictDetails {
                Label("No conflicting paths in this comparison",systemImage:"arrow.triangle.branch").foregroundStyle(.orange)
            } else if v.stage=="inspected" {
                Label(unchanged ? "Inspection complete · No changes since last scan":"Inspection complete",systemImage:"checkmark.circle.fill")
                    .font(.subheadline.weight(.semibold)).foregroundStyle(Color.signal)
            } else if ["failed","interrupted","remaining"].contains(v.stage) {
                Label(v.stage=="remaining" ? "A check still needs attention":"Review stopped. Inspect the current files to continue.",systemImage:"exclamationmark.circle").foregroundStyle(.orange)
            }
            if v.draft==nil {Text(v.explanation).font(.subheadline)}
            if let batch=v.batch {
                Label("Combined review · \(batch.tasks.count) "+(v.integrationConflict ? "roles":"tasks"),systemImage:"arrow.triangle.merge").font(.subheadline.bold())
                Text(batch.tasks.compactMap{$0.first}.joined(separator:" · ")).font(.caption).foregroundStyle(Color.quiet)
            } else if !v.task.isEmpty && !v.hostedCheckRepair {
                Text(v.integrationConflict && v.task=="project-base" ? "Current project branch" : (v.integrationConflict ? "Incoming role · ":"Task · ")+v.task).font(.caption).foregroundStyle(Color.quiet)
            }
            ForEach(v.validation ?? [], id:\.self) { line in
                let passed=line.contains("passed") && !line.contains("failed") && !line.contains("skipped") && !line.contains("inconclusive")
                Label(line, systemImage:passed ? "checkmark.circle" : "exclamationmark.triangle")
                    .font(.footnote).foregroundStyle(passed ? Color.green : Color.orange)
            }
            if v.qa {Label("QA failed · See completed tasks for details",systemImage:"exclamationmark.triangle.fill").foregroundStyle(.orange).font(.footnote)}
            if !v.recommendation.isEmpty {Text(v.recommendation).font(.subheadline)}
            if !v.findings.isEmpty {Text(v.findings.joined(separator:" · ")).font(.caption).foregroundStyle(Color.quiet)}
            if v.files.isEmpty && !v.missingConflictDetails && v.stage=="inspected" {
                Text("No file choices are pending. Resolve the blocked check before trying again.").font(.footnote)
            }
        }.padding(.vertical,3)
    }
    @ViewBuilder private func askAgent(_ v:RepairDetail)->some View {
        let answer=v.agent=="question"
        let editing=editingFeedback && feedbackRevision==revision
        if answer || editing {
            VStack(alignment:.leading,spacing:8) {
                TextField(answer ? "Answer or ask a follow-up":"Ask a question or explain what to change",text:$feedback,axis:.vertical)
                    .lineLimit(2...6).textFieldStyle(.roundedBorder)
                    .onChange(of:feedback){_,_ in feedbackRevision=revision}
                if feedback.utf8.count>4000 {Text("Keep feedback under 4 KB.").font(.caption).foregroundStyle(.orange)}
                Button {
                    send("repair-plan",feedback:feedback.trimmingCharacters(in:.whitespacesAndNewlines))
                }label:{Label(answer ? "Reply to agent":"Send to agent",systemImage:"paperplane.fill")}
                    .buttonStyle(EditorButton(primary:true))
                    .disabled(!canSend || feedbackRevision != revision || feedback.utf8.count>4000 || feedback.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
                Text("The agent will prepare a new response. Your files stay unchanged.").font(.caption).foregroundStyle(Color.quiet)
                if !answer {Button("Cancel"){editingFeedback=false}.buttonStyle(.borderless)}
            }.padding(.vertical,4)
        }else{
            Button {
                if feedbackRevision != revision {feedback=""}
                feedbackRevision=revision;editingFeedback=true
            }label:{Label(v.draft==nil ? "Add context or ask a question":"Ask a question or request changes",systemImage:"bubble.left.and.bubble.right")}
            .font(.subheadline).buttonStyle(.borderless)
        }
        if let turns=v.draft?.dialogue,!turns.isEmpty {
            DisclosureGroup("Conversation · \(turns.count)"){
                ForEach(turns.indices,id:\.self){i in Text(verbatim:turns[i]).font(.footnote).textSelection(.enabled)}
            }.font(.subheadline)
        }
    }
    @ViewBuilder private func controls(_ v:RepairDetail,_ o:RepairOffer)->some View {
        let open=expanded==revision
        let reviewing=v.stage=="review"
        let manual=v.primaryAction=="files"
        if v.canChooseSides {
            VStack(alignment:.leading,spacing:6) {
                Label("Choose a version for every file",systemImage:"arrow.left.arrow.right").font(.headline)
                Text("Selected \(selections.count) of \(v.files.count). The desktop will prepare a draft. You can review it before anything is applied.").font(.footnote).foregroundStyle(Color.quiet)
            }
            if !open {
                Button("Compare versions"){expanded=revision;showAll=true}.buttonStyle(EditorButton(primary:true))
            }
        } else if v.agent != "question" && !(editingFeedback && feedbackRevision==revision) && ((!reviewing && !manual) || !open) {
            VStack(alignment:.leading,spacing:7) {
                Button {
                    if reviewing || manual {expanded=revision;showAll=reviewing;search=""}
                    else {send(v.primaryAction)}
                } label: {
                    switch v.primaryAction {
                    case "files":Label("Review \(v.files.count) files",systemImage:"doc.on.doc")
                    case "review":Label(v.draft?.userSelection==true ? "Review your choices":"Review proposed changes",systemImage:"checklist")
                    case "repair-inspect":Label(v.hostedCheckRepair ? "Inspect failed check" : v.missingConflictDetails ? "Refresh branch comparison" : "Inspect conflicts",systemImage:"doc.text.magnifyingglass")
                    case "repair-recheck":Label("Recheck merge",systemImage:"arrow.triangle.2.circlepath")
                    default:Label("Fix with agent",systemImage:"wand.and.stars")
                    }
                }.buttonStyle(EditorButton(primary:true)).disabled(!reviewing && !manual && !canSend)
                Text(v.agent=="desktop" ? "Recheck after fixing the issue on the owning desktop. Completed work stays saved." : manual ? "Combine unique edits on the desktop, then recheck the merge." : reviewing ? "Check the proposed changes before deciding." : v.primaryAction=="repair-plan" ? "Get a proposal on this desktop. You decide what to apply." : v.primaryAction=="repair-recheck" ? "Runs merge checks only. Completed tasks stay done." : "Compare local files with completed work. No files will change.")
                    .font(.caption).foregroundStyle(Color.quiet)
            }.padding(.vertical,3)
        }
        if reviewing && v.agent=="patch" && !v.hostedCheckRepair && !v.integrationConflict && v.batch==nil && !open {
            Button { send("repair-plan",feedback:"Combine all remaining completed task branches for this role. Keep compatible fixes from the previous review and show the full conflict resolution together.") }
            label:{ Label("Rebuild with remaining tasks",systemImage:"arrow.triangle.merge") }
                .buttonStyle(.borderless).disabled(!canSend)
        }
        if !v.files.isEmpty {
            if !v.canChooseSides && ((!reviewing && !manual) || open) {
                Button {
                    expanded=open ? "":revision;showAll=reviewing;search=""
                } label:{
                    HStack {
                        Image(systemName:"doc.on.doc")
                        VStack(alignment:.leading,spacing:3){
                            Text(v.comparisonTitle).font(.subheadline.bold())
                            Text(v.comparisonCounts).font(.caption).foregroundStyle(Color.quiet)
                        }
                        Spacer()
                        Image(systemName:open ? "chevron.up":"chevron.down").font(.caption.bold())
                    }.frame(minHeight:44).contentShape(Rectangle())
                }.buttonStyle(.borderless).accessibilityValue(open ? "Expanded":"Collapsed")
            }
            if open {
                comparison(v,o)
                if v.canChooseSides {
                    let prompt=v.selection(selections)
                    Button {
                        guard let prompt else{return}
                        send("repair-choose",expected:o,feedback:prompt)
                    } label:{
                        Label("Prepare draft from choices",systemImage:"doc.badge.plus")
                    }.buttonStyle(EditorButton(primary:true)).disabled(!canSend || prompt==nil || !search.isEmpty)
                    if !search.isEmpty {Button("Show all files before preparing the draft"){search=""}}
                    if !selections.isEmpty {Button("Clear choices"){selections.removeAll()}.buttonStyle(.borderless)}
                }
                if manual {
                    VStack(alignment:.leading,spacing:6){
                        Text("After combining any unique edits on the desktop, run the checks again.").font(.footnote).foregroundStyle(Color.quiet)
                        Button("Recheck merge"){send("repair-recheck")}.buttonStyle(EditorButton(primary:true)).disabled(!canSend)
                    }
                }
            }
        }
        DisclosureGroup(isExpanded:$showOptions) {
            if reviewing || v.agent=="question" {
                Button("Dismiss proposal",role:.destructive){send("repair-dismiss")}.disabled(!canSend)
            }else{
                if v.primaryAction != "repair-inspect" {
                    Button("Inspect again"){send("repair-inspect")}.disabled(!canSend)
                }
                if v.primaryAction != "repair-recheck" && !(manual && open) {
                    Button("Recheck merge"){send("repair-recheck")}.disabled(!canSend)
                }
                if v.agent != "desktop" && v.primaryAction != "repair-plan" && !v.files.isEmpty {
                    Button(manual ? "Ask the agent again":"Fix with agent"){send("repair-plan")}.disabled(!canSend)
                }
                if !v.files.isEmpty && v.reason=="edits" {
                    VStack(alignment:.leading,spacing:5) {
                        Button("Prepare a backup without an agent"){send("repair-prepare")}.disabled(!canSend)
                        Text("Preview a plan to set local edits aside. Nothing moves until you confirm.").font(.caption).foregroundStyle(Color.quiet)
                    }
                }
            }
            if !peers.isEmpty || cloudDraft != nil {secondOpinion}
            if let backup=v.backup {
                Text("Saved Git backup\n"+backup).font(.caption.monospaced()).textSelection(.enabled)
            }
        } label:{Label("More options",systemImage:"ellipsis.circle").font(.subheadline)}
    }
    private var secondOpinion:some View {
        Group {
            Picker("Second opinion",selection:$destination){
                Text("Choose reviewer").tag("")
                ForEach(peers){d in Text(studio.desktopName(d.feed)).tag(d.feed)}
                if cloudDraft != nil{Text("Cloud").tag("cloud")}
            }
            if target != feed {
                Text(target=="cloud" ? "Cloud review uses the synced checkpoint and file list. Usage may be billed. Find the report in cloud tasks.":"This desktop can advise without changing the owner’s files.").font(.caption).foregroundStyle(Color.quiet)
                Button("Request second opinion"){
                    if target=="cloud"{Task{await cloud()}}else{send("repair-consult")}
                }.disabled(!canSend || (target=="cloud" ? cloudDraft==nil || !cloudJob.isEmpty : !peers.contains{$0.feed==target && $0.ready}))
            }
        }
    }
    @ViewBuilder private func comparisonRow(_ v:RepairDetail,_ o:RepairOffer,_ i:Int)->some View {
        let file=v.files[i]
        let row=v.draft?.rows.first{$0.index==i}
        DisclosureGroup {
            Text(file.path).font(.caption).textSelection(.enabled)
            Text("Local   "+(file.local ?? "Deleted")+"\nTask    "+(file.committed ?? "Missing")).font(.caption.monospaced()).textSelection(.enabled)
        }label:{
            VStack(alignment:.leading,spacing:4){
                Text((file.path as NSString).lastPathComponent).font(.subheadline.weight(.medium))
                Text(file.label).font(.caption).foregroundStyle(file.change=="same" ? Color.signal:Color.quiet)
                if let row {
                    Text(row.choiceTitle).font(.caption.bold()).foregroundStyle(Color.linkBlue)
                    Text(verbatim:row.why).font(.footnote).foregroundStyle(Color.quiet)
                }
                if v.agent=="resolve",v.choices.indices.contains(i){
                    Text(v.choices[i]=="task" ? "Keep task version":"Keep current version").font(.caption.bold()).foregroundStyle(Color.linkBlue)
                }
            }
        }
        if let row,!row.diff.isEmpty,let draft=v.draft {
            let edits=v.reason=="edits"
            let label=edits ? "Task " : "Current "
            let commit=edits ? draft.incoming : draft.parent
            let base:String=v.batch != nil && edits ? "Task group" : label+String(commit.prefix(8))
            let changes=draft.rows.compactMap { item -> CodeChange? in
                guard !item.diff.isEmpty,v.files.indices.contains(item.index) else {return nil}
                return CodeChange(path:v.files[item.index].path,patch:item.diff,base:base)
            }
            ShowCodeChanges(file:CodeChange(path:file.path,patch:row.diff,base:base),files:changes,review:ReviewThread(scope:scope,feed:feed,revision:o.digest))
                .id(revision+"|"+file.path)
        }
    }
    @ViewBuilder private func comparison(_ v:RepairDetail,_ o:RepairOffer)->some View {
        let reviewing=v.stage=="review"
        let indices=v.files.indices.filter{search.isEmpty || v.files[$0].path.localizedCaseInsensitiveContains(search)}
        let shown=showAll || v.canChooseSides || !search.isEmpty ? indices:Array(indices.prefix(4))
        if reviewing {
            Text(v.approvalDetail).font(.footnote)
            if let draft=v.draft {
                Text((v.reason=="edits" ? "Changes against task ":"Changes against role ")+String((v.reason=="edits" ? draft.incoming:draft.parent).prefix(8)))
                    .font(.caption.monospaced()).foregroundStyle(Color.quiet)
            }
        }
        if let rows=v.draft?.rows,!rows.isEmpty,reviewing {
            let combined=rows.filter{$0.choice=="combined"}.count
            let local=rows.filter{$0.choice=="local"}.count
            Text("\(combined) combined · \(local) local · \(rows.count-combined-local) task")
                .font(.footnote.weight(.semibold)).foregroundStyle(Color.linkBlue)
        }
        if v.files.count>4 {
            TextField("Find a file",text:$search).textInputAutocapitalization(.never).autocorrectionDisabled()
        }
        if shown.isEmpty {Text("No files match your search.").font(.footnote)}
        ForEach(shown,id:\.self) {i in
            let file=v.files[i]
            let row=v.draft?.rows.first{$0.index==i}
            DisclosureGroup {
                Text(file.path).font(.caption).textSelection(.enabled)
                Text("Local   "+(file.local ?? "Deleted")+"\nTask    "+(file.committed ?? "Deleted")).font(.caption.monospaced()).textSelection(.enabled)
            }label:{
                VStack(alignment:.leading,spacing:4){
                    Text((file.path as NSString).lastPathComponent).font(.subheadline.weight(.medium))
                    Text(file.label).font(.caption).foregroundStyle(file.change=="same" ? Color.signal:Color.quiet)
                    if v.wholeFile(i) {
                        Label("Whole file · No text merge",systemImage:"doc.richtext").font(.caption).foregroundStyle(Color.orange)
                    }
                    if let row {
                        Text(row.choice=="combined" ? row.choiceTitle:file.sideLabel(local:row.choice=="local")).font(.caption.bold()).foregroundStyle(Color.linkBlue)
                        Text(verbatim:row.why).font(.footnote).foregroundStyle(Color.quiet)
                    }
                    if v.agent=="resolve",v.choices.indices.contains(i){
                        Text(file.sideLabel(local:v.choices[i]=="role")).font(.caption.bold()).foregroundStyle(Color.linkBlue)
                    }
                }
            }
            if v.canChooseSides {
                VStack(alignment:.leading,spacing:8) {
                    ForEach(["L","T"],id:\.self){side in
                        Button {selections[i]=side} label:{
                            Label(file.sideLabel(local:side=="L"),systemImage:selections[i]==side ? "checkmark.circle.fill":"circle")
                                .frame(maxWidth:.infinity,minHeight:40,alignment:.leading).contentShape(Rectangle())
                        }.buttonStyle(.borderless).disabled(!canSend)
                        .accessibilityValue(selections[i]==side ? "Selected":"Not selected")
                    }
                }
            }
            if let row,!row.diff.isEmpty,let draft=v.draft {
                let base=v.batch != nil && v.reason=="edits" ? "Task group" : (v.reason=="edits" ? "Task " : "Current ")+String((v.reason=="edits" ? draft.incoming : draft.parent).prefix(8))
                let changes=draft.rows.compactMap { item -> CodeChange? in
                    guard !item.diff.isEmpty,v.files.indices.contains(item.index) else {return nil}
                    return CodeChange(path:v.files[item.index].path,patch:item.diff,base:base)
                }
                ShowCodeChanges(file:CodeChange(path:file.path,patch:row.diff,base:base),files:changes)
                    .id(revision+"|"+file.path)
            }
        }
        if !reviewing && !v.canChooseSides && search.isEmpty && v.files.count>4 {
            Button(showAll ? "Show fewer files":"Show all \(v.files.count) files"){showAll.toggle()}
        }
        if reviewing && !search.isEmpty {
            Button("Clear search to review all \(v.files.count) files"){search=""}
        }
        if reviewing && search.isEmpty {
            if v.agent=="patch" {
                Button("Request changes instead"){
                    feedback="";feedbackRevision=revision;editingFeedback=true
                    expanded="";showAll=false
                }
            }
            Button(v.approvalTitle){approval=confirmation;showApproval=approval != nil}
                .buttonStyle(EditorButton(primary:true)).disabled(!canSend || confirmation==nil || (editingFeedback && feedbackRevision==revision))
                .confirmationDialog(v.approvalTitle+" on "+studio.desktopName(feed)+"?",isPresented:$showApproval,titleVisibility:.visible){
                    Button(v.approvalTitle){confirmApply()}
                    Button("Cancel",role:.cancel){}
                }message:{Text(v.approvalDetail)}
        }
    }
    private func confirmApply() {
        guard let a=approval,a==confirmation else{status="The review changed. Inspect again.";return}
        send("repair-apply",expected:a.offer)
    }
    private func load() async {
        let key=revision
        guard let o=offer,o.stage != "working",let session=host?.session else{return}
        do{
            let value=try await studio.repairDetail(o,feed:feed,scope:scope,session:session)
            guard !Task.isCancelled,key==revision else{return}
            if value.stage=="inspected" && loaded != key {
                unchanged = !previousSnapshot.isEmpty && previousSnapshot==value.snapshot
                previousSnapshot=value.snapshot
                expanded=key
            }
            if loaded != key && value.agent=="question" {feedback="";feedbackRevision=key}
            if value.canChooseSides {expanded=key;showAll=true}
            detail=value;loaded=key
        }catch{if key==revision && !Task.isCancelled{detail=nil;loaded=key}}
    }
    private var peerKey:String{
        guard let d=peers.first(where:{$0.feed==target}) else{return ""}
        return d.repairs?.first{$0.id==idea && $0.stage=="advice"}?.digest ?? ""
    }
    private func loadAdvice()async{
        advice=""
        guard !peerKey.isEmpty,let p=peers.first(where:{$0.feed==target})?.repairs?.first(where:{$0.digest==peerKey}),
              let bytes=try? await studio.client().object(scope,p.digest),let v=try? p.verified(bytes),
              !Task.isCancelled,v.binding==offer?.digest else{return}
        advice=studio.desktopName(target)+" · "+v.recommendation+" "+v.findings.joined(separator:", ")
    }
    private func send(_ op:String,expected:RepairOffer?=nil,feedback:String=""){
        guard canSend,let device=host,let o=offer,let v=verified,let base=studio.space,base.scope==scope,
              expected==nil || expected==o,op != "repair-apply" || (expected==o && v.stage=="review"),
              op != "repair-choose" || (expected==o && v.selection(selections)==feedback),
              !v.checksOnly || (op=="repair-recheck" && expected==o && feedback.isEmpty),
              let dest=studio.devices.first(where:{$0.feed==(op=="repair-consult" ? target:feed)}) else{
            status="The review changed. Refresh before trying again.";return
        }
        showOptions=false;status=""
        studio.sendRepair(op,offer:o,owner:device,target:dest,base:base,feedback:feedback)
        if op=="repair-recheck",let reason=v.diagnostic,let request,request.original==o.digest {
            priorCheck=(request.id,reason)
        }
    }
    private func cloud()async{
        guard !submitting,let draft=cloudDraft,cloudJob.isEmpty else{return}
        submitting=true;defer{submitting=false}
        do{try await studio.submitTask(draft);cloudJob=draft.id;status="Cloud review queued. Open cloud tasks for the report."}
        catch{status="Cloud review unavailable. Try the owning desktop."}
    }
}

struct WorkflowMergeChecks:View {
    @EnvironmentObject private var studio:Studio
    let run:DesktopActivity.Run
    let feed,scope:String
    var embedded=false
    @State private var verified:MacMerge.Detail?
    @State private var snapshot:MergeSnapshot?
    @State private var loaded=""
    @State private var problem=false
    private var device:DesktopDevice? {
        studio.space?.scope==scope ? studio.devices.first{$0.feed==feed}:nil
    }
    private var current:DesktopActivity.Run? {
        guard studio.space?.scope==scope else{return nil}
        return studio.verifiedReviews?.desktop.first{$0.feed==feed}?.items.first{$0.id==run.id}
    }
    private var entry:Entry? {
        studio.mergeReportFile(scope:scope,feed:feed)
    }
    private var version:String {
        let signature=current?.mergeOffer(on:device,feed:feed)?.digest ?? "-"
        return [scope,feed,run.id,entry?.blob?.h ?? "-",current?.mergeState ?? "-",signature,device?.session ?? "-"].joined(separator:"/")
    }
    private var evidence:MergeSnapshot? {loaded==version ? snapshot:nil}
    @State private var refreshing=false
    @State private var refreshed:Date?
    @State private var retry=0
    var body:some View {
        let active=current ?? run
        let previous=evidence.map{ $0.state == .stale || ($0.state == .blocked) != active.mergeBlocked } ?? false
        Section {
            VStack(alignment:.leading,spacing:9){
                HStack {
                    Label(active.mergeBlocked ? "Merge blocked":active.stateLabel,systemImage:active.mergeBlocked ? "exclamationmark.triangle.fill":"arrow.triangle.merge")
                        .foregroundStyle(active.mergeBlocked ? Color.orange:Color.signal)
                        .font(.subheadline.bold())
                    Spacer()
                    Button {Task{await refresh()}} label:{
                        if refreshing {ProgressView().frame(width:44,height:44)}
                        else {Image(systemName:"arrow.clockwise").frame(width:44,height:44).contentShape(Rectangle())}
                    }.buttonStyle(.borderless).accessibilityLabel("Refresh merge status").disabled(refreshing || studio.space?.scope != scope)
                }
                if !embedded {
                    Text(active.displayTitle).font(.headline)
                    Label(studio.desktopName(feed)+" · \(active.tasks.count) tasks complete",systemImage:"desktopcomputer")
                        .font(.caption).foregroundStyle(Color.quiet)
                }
                if let refreshed {
                    Text(problem || studio.deviceError || studio.note != nil ? "Refresh incomplete. Pull down to try again.":"Refreshed "+refreshed.formatted(date:.omitted,time:.standard))
                        .font(.caption).foregroundStyle(Color.quiet)
                }
            }.padding(.bottom,5)
            if !previous,let record=evidence,let gate=record.firstBlock,active.mergeBlocked {
                VStack(alignment:.leading,spacing:5) {
                    Label(gate.gate.title+" blocked",systemImage:"exclamationmark.triangle").font(.subheadline.bold()).foregroundStyle(.orange)
                    Text(record.reviewIssue ?? gate.gate.suggestion).font(.footnote)
                }
            }
            if let offer=current?.mergeOffer(on:device,feed:feed),let session=device?.session {
                if embedded,loaded==version,let verified {
                    if let rows=verified.checks {
                        Text("Required checks").font(.headline)
                        MergeCheckRows(rows:rows)
                    }
                    VerifiedChanges(detail:verified,review:ReviewThread(scope:scope,feed:feed,revision:offer.digest))
                        .id(offer.digest)
                }
                NavigationLink {
                    MacMergeReview(feed:feed,scope:scope,session:session,offer:offer)
                        .id(scope+feed+session+offer.digest)
                }label:{Label("Review changes and merge",systemImage:"arrow.triangle.merge").font(.headline)}
            } else if active.mergeBlocked || (active.allDone && active.gate=="approved" && device?.repairs?.contains(where:{$0.id==run.id && $0.stage != "advice"})==true) {
                MergeRecovery(feed:feed,scope:scope,idea:run.id,paused:active.manualPause==true,refreshNumber:retry)
                    .id(scope+feed+run.id)
            } else if active.mergeState=="merged" {
                Label("Merged on "+studio.desktopName(feed),systemImage:"checkmark.circle").foregroundStyle(Color.signal)
            } else if current==nil || device?.connected != true {
                Label("Last synced results. Reconnect the owning desktop to approve.",systemImage:"clock")
            } else if current?.manualPause==true {
                Label("Resume this workflow before merging.",systemImage:"pause.circle")
            } else if !previous,let issue=evidence?.reviewIssue {
                Label(issue,systemImage:"exclamationmark.triangle").foregroundStyle(.orange)
            } else if loaded==version && active.mergeState=="ready to merge" {
                Label("The desktop completed checks but hasn’t shared an approvable diff. Refresh to fetch the latest review. Private or oversized changes need desktop review.",systemImage:"lock.shield").foregroundStyle(.orange)
            } else if loaded==version {
                Label("All tasks finished. The desktop hasn’t reported a merge result yet.",systemImage:"clock")
            }
            if let record=evidence {
                if previous {Text("Previous checks").font(.headline)}
                DisclosureGroup {
                    if previous {
                        Label("Earlier results. Refresh to check the current revision.",systemImage:"clock.arrow.circlepath").foregroundStyle(.orange)
                    }
                    MergeCheckRows(rows:record.rows)
                    if let time=record.checked {
                        LabeledContent("Checked"){Text(Date(timeIntervalSince1970:Double(time)/1000).formatted(date:.abbreviated,time:.shortened))}.font(.footnote)
                    }
                    if let base=record.base,let head=record.head {
                        Text("Project\n"+base+"\n\nIntegration\n"+head).font(.caption.monospaced()).textSelection(.enabled)
                    }
                }label:{Label((previous ? "View earlier results" : "Merge checks")+" · \(record.rows.count)",systemImage:"checklist").font(.subheadline)}
            }else if loaded != version {
                ProgressView("Reading checks…")
            }else if embedded,verified != nil {
                Text("This Mac provided a combined check result.").font(.footnote).foregroundStyle(Color.quiet)
            }else{
                Text(problem ? "Couldn’t verify the latest checks. Refresh to retry.":"Waiting for detailed checks to sync.").font(.footnote).foregroundStyle(Color.quiet)
            }
            DisclosureGroup {
                ForEach(active.tasks) { task in
                    DesktopTaskSummary(run:active,feed:feed,task:task,current:current != nil)
                }
            }label:{Label("Completed tasks · \(active.tasks.count)",systemImage:"checkmark.circle").font(.subheadline)}
        }.listRowBackground(Color.ink).task(id:version+"/"+studio.foregroundEpoch.uuidString){await load()}
    }
    private func refresh()async{
        guard !refreshing else{return}
        refreshing=true;defer{refreshing=false}
        let epoch=studio.foregroundEpoch
        await studio.refreshMerge(scope:scope)
        guard !Task.isCancelled,epoch==studio.foregroundEpoch,studio.space?.scope==scope else{return}
        await load()
        retry+=1;refreshed=Date()
    }
    private func load() async {
        let key=version
        let epoch=studio.foregroundEpoch
        let offer=embedded ? current?.mergeOffer(on:device,feed:feed):nil
        verified=nil
        var report:(snapshot:MergeSnapshot,captured:Int64)?
        var preview:MacMerge.Detail?
        var failed=false
        do {report=try await studio.mergeEvidence(scope:scope,feed:feed,idea:run.id)}
        catch {failed=true}
        guard !Task.isCancelled,key==version,studio.foregroundEpoch==epoch else{return}
        if let offer {
            do {
                let api=try await studio.client()
                guard !Task.isCancelled,key==version,studio.foregroundEpoch==epoch else{return}
                let detail=try offer.verified(await api.object(scope,offer.digest))
                guard report.map({!$0.snapshot.conflicts(with:detail,captured:$0.captured)}) ?? true else {
                    throw Issue.stale
                }
                preview=detail
            } catch {failed=true}
        }
        guard !Task.isCancelled,key==version,studio.foregroundEpoch==epoch else{return}
        snapshot=report?.snapshot
        verified=preview
        problem=failed
        loaded=key
    }
}

private struct VerifiedChanges:View {
    let detail:MacMerge.Detail
    let review:ReviewThread
    @State private var selected:CodeChange?
    private var diffs:[CodeChange] {
        detail.files.compactMap {file in
            guard let patch=file.patch,file.lfsPointer==nil else{return nil}
            return CodeChange(path:file.path,patch:patch,base:"Current")
        }
    }
    var body:some View {
        VStack(alignment:.leading,spacing:8) {
            Text("Merge review").font(.title2.bold())
            Label(detail.source,systemImage:"arrow.triangle.branch").lineLimit(2)
            Label(detail.branch,systemImage:"arrow.turn.down.right")
        }
        .font(.subheadline).textSelection(.enabled)
        .fullScreenCover(item:$selected){file in CodeChangesScreen(files:diffs,initial:file,review:review)}
        ForEach(detail.files.prefix(4)){file in
            if let patch=file.patch,file.lfsPointer==nil {
                Button {
                    selected=CodeChange(path:file.path,patch:patch,base:"Current")
                } label:{
                    HStack {
                        Label(file.name,systemImage:"doc.text").lineLimit(2).truncationMode(.middle)
                        Spacer()
                        Text("+\(file.insertions)").foregroundStyle(Color.signal)
                        Text("−\(file.deletions)").foregroundStyle(Color.caution)
                        Image(systemName:"chevron.right").font(.footnote).foregroundStyle(Color.quiet)
                    }.frame(minHeight:44).contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityIdentifier("merge.file."+file.path)
            } else {
                NavigationLink {MacMergeFile(change:file,plan:detail,scope:review.scope,review:review)}
                    label:{Label(file.name,systemImage:"doc")}
            }
        }
        if detail.files.count>4 {Text("Open the full review for all \(detail.files.count) files.").font(.footnote)}
    }
}

// Only a complete, verified diff can enable a local merge. Source code travels
// through the same immutable workspace object path as the synced project files.
private struct MacMergeReview: View {
    #if DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE
    @EnvironmentObject private var simulator:MergeSimulator
    #endif
    @EnvironmentObject private var studio:Studio
    let feed,scope,session:String
    let offer:MacMerge
    @State private var replacement:MacMerge?
    @State private var newSession:String?
    @State private var loading=false
    @State private var refreshCount=0
    var body:some View {
        let latest=replacement ?? offer,owner=newSession ?? session
        VerifiedMergeReview(feed:feed,scope:scope,session:owner,offer:latest,refreshCount:refreshCount,
                            refreshing:loading,refresh:refresh)
            // Drop the old confirmation, filters, checked bytes and ticket
            // together whenever a replacement session or digest is selected.
            .id([scope,feed,owner,latest.id,latest.digest].joined(separator:"/"))
    }
    private func refresh() async {
        guard !loading,scope==studio.space?.scope else{return}
        let epoch=studio.foregroundEpoch
        loading=true
        defer {loading=false}
        await studio.refreshMerge(scope:scope)
        guard !Task.isCancelled,scope==studio.space?.scope,epoch==studio.foregroundEpoch else{return}
        if let device=studio.devices.first(where:{$0.feed==feed}),
           let next=device.reviewOffers(in:studio.verifiedReviews).first(where:{$0.id==offer.id}),
           let session=device.session {
            replacement=next
            newSession=session
        }
        refreshCount+=1
    }
}

private struct VerifiedMergeReview: View {
    @EnvironmentObject private var studio:Studio
    let feed,scope,session:String
    let offer:MacMerge
    let refreshCount:Int
    let refreshing:Bool
    let refresh:() async -> Void
    @State private var checkedKey=""
    @State private var loading=false
    private var reportKey:String {
        let hash=studio.mergeReportFile(scope:scope,feed:feed)?.blob?.h ?? "-"
        return "\(studio.foregroundEpoch)/\(hash)/\(refreshCount)"
    }
    @State private var detail:MacMerge.Detail?
    @State private var reviewed:Data?
    @State private var sending=false
    @State private var confirmation=false
    @State private var problem:String?
    @State private var receipt:DesktopDevice.Receipt?
    @State private var ticket=UUID()
    @State private var search=""
    @State private var status="all"
    private var device:DesktopDevice? {
        studio.space?.scope==scope ? studio.devices.first(where:{$0.feed==feed && $0.session==session}) : nil
    }
    private var current:Bool {
        guard let device,device.connected,device.supportsReview,device.merges?.valid==true,
              device.merges?.items.contains(offer)==true else{return false}
        let run=studio.verifiedReviews?.desktop.first{$0.feed==feed}?.items.first{$0.id==offer.id}
        return run==nil || run?.mergeOffer(on:device,feed:feed)==offer
    }
    private var identity:DecisionIdentity {DecisionIdentity(scope:scope,feed:feed,idea:offer.id,kind:"merge",digest:offer.digest)}
    private var enabled:Bool {
        current && device?.ready==true && reviewed?.digest==offer.digest && !sending && receipt==nil &&
        !identity.pending(on:device) && !refreshing && !loading && checkedKey==reportKey && problem==nil
    }
    var body:some View {
        List {
            requestStatus
            if let d=detail,current,checkedKey==reportKey {
                overview(d)
                files(d)
                if receipt==nil {
                    Section {
                        Button {confirmation=true} label:{
                            Label(sending ? "Sending to desktop…" : "Approve and merge…",systemImage:"arrow.triangle.merge").font(.headline)
                        }.disabled(!enabled)
                    } footer: {
                        Text("Save open Unity scenes first. The desktop checks both branches again before creating a local merge commit. Push separately.")
                    }
                }
            } else if problem==nil && current {ProgressView("Checking the reviewed changes…")}
        }
        .scrollContentBackground(.hidden).background(Color.ink)
        .navigationTitle("Review merge")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable {if !sending {await refresh()}}
        .task(id:offer.digest+String(current)+reportKey){
            confirmation=false;checkedKey="";reviewed=nil;detail=nil;problem=nil
            guard current else{return}
            await load()
            #if DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE
            await exerciseMerge()
            #endif
        }
        .confirmationDialog("Merge into "+(detail?.branch ?? "the project")+" on desktop?",isPresented:$confirmation,titleVisibility:.visible) {
            Button("Approve and merge on desktop"){Task{await decide()}}
        } message: {
            if let d=detail {
                Text("Apply \(d.files.count) file changes from \(d.head.prefix(8)) to \(d.branch) at \(d.base.prefix(8)) on \(device?.name ?? "Desktop")? This updates the local checkout. It won’t push to GitHub.")
            }
        }
    }
    @ViewBuilder private var requestStatus:some View {
        if let receipt { DesktopReceiptLine(receipt:receipt,device:device) }
        else if identity.pending(on:device) { PendingPhoneDecision(identity:identity,device:device) }
        else if !current {
            Label("This review expired or the owning desktop went offline. Refresh to load the latest verified changes.",systemImage:"clock").foregroundStyle(.orange)
        }
        if let problem {Text(problem).foregroundStyle(.orange)}
        if !current || problem != nil || refreshing || receipt != nil {
            Button {Task{await refresh()}} label:{
                if refreshing {ProgressView("Refreshing review…")}
                else {Label("Refresh review",systemImage:"arrow.clockwise")}
            }.disabled(refreshing || sending)
        }
    }
    @ViewBuilder private func overview(_ d:MacMerge.Detail)->some View {
        let insertions:Int=d.files.reduce(0){$0+$1.insertions}
        let deletions:Int=d.files.reduce(0){$0+$1.deletions}
        Section {
            Label(device?.name ?? "Desktop disconnected",systemImage:"desktopcomputer")
            Text(verbatim:d.title).font(.headline).textSelection(.enabled)
            VStack(alignment:.leading,spacing:6) {
                Text(d.source+" · "+String(d.head.prefix(8))).foregroundStyle(.secondary)
                Label(d.branch+" · "+String(d.base.prefix(8)),systemImage:"arrow.turn.down.right").foregroundStyle(Color.signal)
            }.font(.caption.monospaced()).textSelection(.enabled)
            Text("\(d.files.count) changed files").font(.subheadline.weight(.semibold))
            HStack {
                Text("+\(insertions)").foregroundStyle(Color.signal)
                Text("−\(deletions)").foregroundStyle(.red)
                Spacer()
                Text("\(d.tasks) tasks complete").foregroundStyle(.secondary)
            }.font(.callout.monospacedDigit())
            if let first=d.qa.first,first.hasPrefix("Private desktop notes ·") || first.hasPrefix("Private assignments hidden") {
                Label(first.components(separatedBy:"\n\n")[0],systemImage:"lock.shield").font(.footnote).foregroundStyle(.orange).textSelection(.enabled)
            }
            checkDetails(d)
        }
    }
    @ViewBuilder private func checkDetails(_ d:MacMerge.Detail)->some View {
        DisclosureGroup("Checks, QA and revisions") {
            if let rows=d.checks {MergeCheckRows(rows:rows)}
            else {Text("This desktop supplied a combined check result.").foregroundStyle(.secondary)}
            Text("Checked "+Date(timeIntervalSince1970:Double(d.checked)/1000).formatted(date:.abbreviated,time:.shortened))
            if d.qa.isEmpty {Text("No separate QA task.").foregroundStyle(.secondary)}
            ForEach(d.qa.indices,id:\.self){i in Text(verbatim:d.qa[i]).textSelection(.enabled)}
            Text("Current\n"+d.base+"\n\nProposed\n"+d.head).font(.caption.monospaced()).textSelection(.enabled)
        }
    }
    @ViewBuilder private func files(_ d:MacMerge.Detail)->some View {
        let shown=d.files.filter{(status=="all" || status==$0.status) && (search.isEmpty || $0.path.localizedCaseInsensitiveContains(search))}
        Section {
            if d.files.count>4 {
                TextField("Filter by filename or path",text:$search).textInputAutocapitalization(.never).autocorrectionDisabled()
                Picker("Change",selection:$status){
                    Text("All").tag("all")
                    Text("Added").tag("added")
                    Text("Edited").tag("modified")
                    Text("Removed").tag("deleted")
                }.pickerStyle(.segmented)
            }
            if shown.isEmpty {Text("No matching files").foregroundStyle(.secondary)}
            ForEach(shown){file in
                NavigationLink {
                    MacMergeFile(change:file,plan:d,scope:scope,review:ReviewThread(scope:scope,feed:feed,revision:offer.digest))
                } label: {
                    VStack(alignment:.leading,spacing:6){
                        Text(file.name).font(.callout.bold())
                        Text(file.path).font(.caption.monospaced()).foregroundStyle(.secondary)
                        HStack {
                            Text(file.status.capitalized).foregroundStyle(file.status=="deleted" ? Color.red:Color.secondary)
                            Spacer()
                            if let pointer=file.lfsPointer {
                                Label("Git LFS · "+ByteCountFormatter.string(fromByteCount:Int64(pointer.size),countStyle:.file),
                                      systemImage:"doc.richtext")
                            } else if file.binary {
                                Label("Binary",systemImage:"doc.richtext")
                            } else {
                                Text("+\(file.insertions)").foregroundStyle(Color.signal)
                                Text("−\(file.deletions)").foregroundStyle(.red)
                            }
                        }.font(.caption.monospacedDigit())
                    }
                }
            }
        } header:{Text("Changed files")} footer:{
            if shown.count != d.files.count {Text("Showing \(shown.count) of \(d.files.count). A merge includes every file.")}
        }
    }
    private func load() async {
        guard current,reviewed==nil else{return}
        let key=reportKey
        loading=true;problem=nil
        defer {if key==reportKey {loading=false}}
        do {
            let link=try await studio.client()
            let data=try await link.object(scope,offer.digest)
            let value=try offer.verified(data)
            let evidence=try await studio.mergeEvidence(scope:scope,feed:feed,idea:offer.id)
            try Task.checkCancellation()
            guard current,key==reportKey else{throw Issue.stale}
            if let evidence,evidence.snapshot.conflicts(with:value,captured:evidence.captured) {
                problem=evidence.snapshot.reviewIssue ?? "The desktop reported a different candidate or a failed check. Refresh after the current checks finish."
                return
            }
            detail=value;reviewed=data;checkedKey=key
        } catch {
            if !Task.isCancelled,key==reportKey {problem="Can’t verify these changes. Reconnect the owning desktop and refresh this review."}
        }
    }
    private func decide() async {
        guard enabled,let mac=device,let base=studio.space,let reviewed else{return}
        let visit=studio.desktopReviewVisit,request=ticket
        sending=true
        defer {sending=false}
        do {
            let key=reportKey
            await studio.pollDesktops()
            let link=try await studio.client()
            guard current,key==reportKey,checkedKey==key,problem==nil,!loading,!refreshing,
                  let latest=studio.reviewHost(mac,base:base,visit:visit) else{throw Issue.stale}
            receipt=try await link.runOnDesktop(latest,in:base,id:request,decision:.merge,merge:offer,reviewed:reviewed) { [self] in
                guard sending,receipt==nil,ticket==request,current,self.reviewed==reviewed,
                      key==reportKey,checkedKey==key,problem==nil,!loading,!refreshing,
                      let live=studio.reviewHost(mac,base:base,visit:visit) else{return false}
                return identity.reserve(request,action:.merge,on:live)
            }
            problem=nil
        } catch let conflict as ActionConflict {
            guard let text=studio.conflictMessage(conflict,feed:feed,ticket:ticket),conflict.operation=="merge" else{return}
            identity.releaseRejected(ticket,action:.merge)
            problem=text
        } catch Issue.stale {problem="The review changed. Refresh to verify the latest commits before approving."}
          catch {problem="Couldn’t confirm the merge. Check Recent requests before trying again."}
        await studio.pollDesktops()
    }
}


private struct MacMergeFile:View {
    #if DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE
    @EnvironmentObject private var simulator:MergeSimulator
    #endif
    @EnvironmentObject private var studio:Studio
    let change:MacMerge.Change
    let plan:MacMerge.Detail
    let scope:String
    let review:ReviewThread
    @State private var result:JobArtifacts?
    @State private var store:ArtifactFiles?
    @State private var notice:String?
    @State private var loading=false
    var body:some View {
        List {
            Section {
                Text(change.path).font(.caption.monospaced()).textSelection(.enabled)
                LabeledContent(change.status.capitalized,value:ByteCountFormatter.string(fromByteCount:Int64(change.previewSize ?? change.bytes),countStyle:.file))
                if let pointer=change.lfsPointer {
                    DisclosureGroup("Git LFS object") {
                        LabeledContent("Git pointer",value:"\(change.bytes) bytes")
                        Text("SHA-256\n"+pointer.hash).font(.caption.monospaced()).textSelection(.enabled)
                    }
                }
                DisclosureGroup("Git file IDs"){
                    if let before=change.before {Text("Before\n"+before).font(.caption.monospaced()).textSelection(.enabled)}
                    if let after=change.after {Text("After\n"+after).font(.caption.monospaced()).textSelection(.enabled)}
                }
            }
            if let size=change.previewSize {
                Section {
                    if size>MacMerge.Change.previewLimit {
                        Label("Above the 256 MiB preview limit. Inspect this file on the Mac.",systemImage:"desktopcomputer")
                            .foregroundStyle(.secondary)
                    } else if let result,let store,let item=result.items.first {
                        NavigationLink {
                            ArtifactDetail(item:item,catalog:result,files:store)
                        } label:{Label("Open verified preview",systemImage:"eye")}
                    } else if loading {ProgressView("Checking the integration copy…")}
                    else {Button("Load proposed file"){Task{await preview()}}}
                    if let notice {Text(notice).font(.callout).foregroundStyle(.orange)}
                } footer:{Text("Only the version matching the proposed Git file can open here.")}
            }
            if let patch=change.patch {
                let file=CodeChange(path:change.path,patch:patch,base:"Current")
                Section {
                    let changes=plan.files.compactMap { entry -> CodeChange? in
                        guard let patch=entry.patch else{return nil}
                        return CodeChange(path:entry.path,patch:patch,base:"Current")
                    }
                    ShowCodeChanges(file:file,files:changes,review:review)
                } header: {
                    Text("+\(change.insertions) added  −\(change.deletions) removed")
                }
            } else if change.status=="deleted" {
                Label("This binary file will be removed.",systemImage:"trash").foregroundStyle(.orange)
            } else { Text("This file has no line diff.").foregroundStyle(.secondary) }
        }
        .navigationTitle(change.name)
        #if DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE
        .task {
            guard simulator.next=="lfs" else{return}
            await preview()
            precondition(notice==MacMerge.Change.PreviewIssue.lfsHash.rawValue && result==nil && store==nil)
            await simulator.capture("lfs",enabled:false,reason:"lfsHash")
            studio.devices=[simulator.owner()]
            simulator.path.append(.repair)
        }
        #endif
        .navigationBarTitleDisplayMode(.inline).workInspector()
    }
    private func preview() async {
        guard !loading,studio.space?.scope==scope else{return}
        loading=true;notice=nil
        defer {loading=false}
        do {
            let name=studio.workspaceName
            guard try Workspace.scope(for:name)==scope else {throw Issue.stale}
            let link=try await studio.client()
            let tree=try await link.workspace(named:plan.treeName(project:name))
            guard studio.space?.scope==scope,let entry=tree.visible.first(where:{$0.path==change.path}),
                  let blob=entry.blob else{throw Issue.stale}
            if let issue=change.previewIssue(hash:blob.h,size:blob.size) {
                notice=issue.rawValue
                return
            }
            let file=ResultItem(id:entry.path,name:change.name,source:.project(entry),detail:entry.path)
            let catalog=JobArtifacts(tool:nil,summary:nil,items:[file],deleted:[],scope:tree.scope,files:[entry.path:entry])
            let cache=ArtifactFiles {
                guard studio.space?.scope==scope else{throw Issue.stale}
                return try await studio.client()
            }
            let url=try await cache.url(file,in:catalog)
            let verified=try await Task.detached(priority:.userInitiated){
                change.matches(try Data(contentsOf:url,options:.mappedIfSafe))
            }.value
            guard verified,studio.space?.scope==scope else{throw Issue.stale}
            result=catalog;store=cache
        } catch {notice="No matching copy is available. Let the desktop finish syncing or inspect this file on the desktop."}
    }
}

struct ProjectReports:View {
    @EnvironmentObject private var studio:Studio
    @State private var reports:[DesktopReport]=[]
    @State private var loaded=""
    @State private var selected=""
    @State private var failed=0
    @State private var problem=false
    @State private var days=7
    private var entries:[Entry] {
        (studio.space?.visible ?? []).filter{$0.path.matches("Docs/Studio/Reports/[0-9a-f-]{36}\\.json")}
    }
    private var version:String {
        guard let space=studio.space else{return ""}
        return ([space.scope]+entries.map{$0.path+($0.blob?.h ?? "")}).joined(separator:"/")
    }
    private var current:DesktopReport? {
        guard version==loaded else{return nil}
        return reports.first(where:{$0.id==selected}) ?? reports.first
    }
    private func mac(_ id:String)->String{
        studio.desktopName(id)
    }
    private func date(_ ms:Int64)->Date { Date(timeIntervalSince1970:Double(ms)/1000) }
    private func flag(_ state:String)->Color {
        switch state {case "pass","go":return .signal;case "fail","no-go":return .red;case "warn","go-with-warnings":return .orange;default:return .secondary}
    }
    private func label(_ s:String)->String {
        switch s {
        case "go":return "Go"
        case "no-go":return "No-go"
        case "go-with-warnings":return "Warnings"
        case "not-configured":return "Not set"
        case "qa-telemetry":return "QA & telemetry"
        case "2d-ui-design":return "2D art & UI"
        case "3d-modeling":return "3D modeling"
        default:return s.replacingOccurrences(of:"-",with:" ").capitalized
        }
    }
    var body:some View {
        List {
            if let report=current{
                Section {
                    if reports.count>1 {
                        Picker("Desktop",selection:$selected) {
                            ForEach(reports){r in Text(mac(r.feed)).tag(r.id)}
                        }
                    } else {Label(mac(report.feed),systemImage:"desktopcomputer")}
                    LabeledContent("Last report change") { Text(date(report.captured),style:.relative) }
                    if let project=report.reports.project {
                        LabeledContent("Unity bridge at capture",value:project.bridgeOnline ? "Online":"Offline")
                        LabeledContent("Studio bundle",value:project.bundleCommitted ? "Committed":"Check on desktop")
                    }
                } footer:{Text("Saved project data from this desktop. Pull to refresh. Live desktop status is in Studio.")}
                if let jam=report.reports.jam,jam.active,let end=jam.endsMs { jamView(jam,end) }
                if let sessions=report.reports.sessions,!sessions.sessions.isEmpty {conflicts(sessions)}
                if let release=report.reports.release{releaseView(release)}
                if let usage=report.reports.usage {usageView(usage)}
                if let performance=report.reports.performance{perfView(performance)}
                if let crashes=report.reports.crashes{crashView(crashes)}
            } else if loaded != version && !problem {
                ProgressView("Loading project reports…")
            } else {
                ContentUnavailableView("No saved reports",systemImage:"chart.bar.doc.horizontal",
                     description:Text("Open this project on your updated desktop. Reconnect Project sync and allow a minute for the first report."))
            }
            if problem || failed>0 {
                Label("Some reports couldn’t be verified. Pull down to try again.",systemImage:"exclamationmark.triangle").foregroundStyle(.orange)
            }
            Section {
                NavigationLink {WorkerToolLibrary(initial:"doctor_quick")} label:{Label("Check project health",systemImage:"stethoscope")}
                NavigationLink {WorkerToolLibrary(initial:"release_status")} label:{Label("Run release checks",systemImage:"checklist")}
                NavigationLink {WorkerToolLibrary(initial:"unity_run_tests")} label:{Label("Run Unity tests",systemImage:"testtube.2")}
            } header:{Text("Cloud tools")} footer:{
                Text("Choose settings and confirm before running. A saved report never starts a job.")
            }
        }
        .navigationTitle("Project reports")
        .navigationBarTitleDisplayMode(.inline)
        .task(id:version) {await load()}
        .refreshable {await studio.sync();await load()}
    }
    private func load() async{
        let key=version
        guard let space=studio.space,!key.isEmpty else{reports=[];loaded="";return}
        let files=entries
        do {
            guard files.count<=32,files.reduce(0,{ $0+min($1.blob?.size ?? 0,1500001) })<=16777216 else{throw Issue.oversized}
            var next=[DesktopReport](),errors=0
            if !files.isEmpty {
                let link=try await studio.client()
                for f in files {
                    try Task.checkCancellation()
                    guard key==version else{return}
                    do {
                        guard let blob=f.blob,blob.size<=1500000 else{throw Issue.invalid}
                        let data=try await link.contents(f,in:space)
                        let feed=((f.path as NSString).lastPathComponent as NSString).deletingPathExtension
                        next.append(try DesktopReport.decode(data,feed:feed))
                    }catch{errors+=1}
                }
            }
            guard !Task.isCancelled,version==key else{return}
            reports=next.sorted{$0.captured>$1.captured}
            if !reports.contains(where:{$0.id==selected}){selected=reports.first?.id ?? ""}
            failed=errors;problem=false;loaded=key
        }catch{if key==version && !Task.isCancelled {problem=true;reports=[];loaded=key}}
    }
    @ViewBuilder private func jamView(_ jam:DesktopReport.Jam,_ end:Int64)->some View {
        Section("Game jam"){
            Text(jam.theme ?? "Game jam").font(.headline)
            if let note=jam.constraints,!note.isEmpty{Text(note).font(.callout)}
            TimelineView(.periodic(from:Date(),by:60)){clock in
                if clock.date>=date(end) {Text("Deadline reached").foregroundStyle(.orange)}
                else {
                    LabeledContent("Time left"){ Text(date(end),style:.relative).foregroundStyle(Color.signal)}
                    if let m=jam.milestones?.first(where:{date($0.deadlineMs)>clock.date}){LabeledContent("Next milestone",value:m.name)}
                }
            }
        }
    }
    @ViewBuilder private func conflicts(_ list:DesktopReport.Sessions)->some View {
        Section("Scene conflicts"){
            ForEach(list.sessions.indices,id:\.self){i in
                let session=list.sessions[i]
                DisclosureGroup {
                    ForEach(session.files.indices,id:\.self){index in Text(session.files[index]).font(.caption.monospaced()).textSelection(.enabled)}
                    Text(session.stale ? "The branches moved. Refresh on the desktop." : "Resolve the changes in the desktop scene merge window.").font(.caption)
                } label:{Label(session.branch,systemImage:"exclamationmark.triangle").foregroundStyle(.orange)}
            }
        }
    }
    @ViewBuilder private func releaseView(_ release:DesktopReport.Release)->some View {
        Section {
            HStack {
                Text(release.version.map{"Version "+$0} ?? "Release checklist").font(.headline)
                Spacer()
                Text(label(release.verdict)).bold().foregroundStyle(flag(release.verdict))
            }
            let failed=release.items.filter{$0.status=="fail"}
            let warnings=release.items.filter{$0.status=="warn"}
            LabeledContent("Needs attention",value:"\(failed.count) failed · \(warnings.count) warnings").font(.callout)
            ForEach(failed) { row in checkRow(row) }
            let remaining=release.items.filter{$0.status != "fail"}
            if !remaining.isEmpty {
                DisclosureGroup("Other checks (\(remaining.count))"){ForEach(remaining){row in checkRow(row)}}
            }
        } header:{Text("Desktop release checks")} footer:{Text("This is the recorded desktop verdict. Confirm the latest project and player before publishing.")}
    }
    private func checkRow(_ row:DesktopReport.Release.Item)->some View {
        HStack(alignment:.top){
            VStack(alignment:.leading,spacing:4) {
                Text(row.title).font(.callout)
                Text(row.atMs.map{date($0).formatted(date:.abbreviated,time:.shortened)} ?? "No run recorded").font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            Text(label(row.status)).font(.callout.bold()).foregroundStyle(flag(row.status))
        }
    }
    @ViewBuilder private func usageView(_ usage:DesktopReport.Usage)->some View {
        let roles=usage.totals(days:days,at:Date())
        let count=roles.reduce(Int64(0)){$0+$1.1}
        Section {
            Picker("Time range",selection:$days){
                Text("24 hours").tag(1);Text("7 days").tag(7);Text("All").tag(0)
            }.pickerStyle(.segmented)
            LabeledContent("Tokens",value:count.formatted()).font(.headline.monospacedDigit())
            ForEach(roles.indices,id:\.self){i in
                VStack(alignment:.leading,spacing:8){
                    LabeledContent(label(roles[i].0),value:roles[i].1.formatted()).font(.callout)
                    ProgressView(value:Double(roles[i].1),total:Double(max(count,1))).tint(.signal)
                }.padding(.vertical,4)
            }
            if usage.total>usage.rows.count {Text("Showing \(usage.rows.count) of \(usage.total) sessions.").font(.caption).foregroundStyle(.orange)}
            NavigationLink("View usage by feature and task"){WorkerToolLibrary(initial:"usage_report")}
        } header:{Text("Codex usage on desktop")} footer:{Text("Counts sessions by their last update. Cloud-only sessions and media credits are excluded.")}
    }

    @ViewBuilder private func perfView(_ perf:DesktopReport.Performance)->some View{
        Section {
            if perf.profilerRuns.isEmpty && perf.builds.isEmpty {Text("No recorded scenes or player builds.").foregroundStyle(.secondary)}
            ForEach(perf.profilerRuns.indices,id:\.self){i in
                let scene=perf.profilerRuns[i]
                if let latest=scene.runs.last {
                    VStack(alignment:.leading,spacing:8){
                        Text(scene.scene).font(.callout.bold()).textSelection(.enabled)
                        HStack {
                            Text(latest.p95Ms.map{String(format:"%.1f ms · p95",$0)} ?? "No p95 sample")
                                .font(.title3.monospacedDigit().bold())
                            Spacer()
                            Text(latest.pass ? "Passed":"Failed").foregroundStyle(latest.pass ? Color.signal:Color.red).font(.callout.bold())
                        }
                        if scene.runs.compactMap(\.p95Ms).count>1 {
                            Chart {
                                ForEach(scene.runs.indices,id:\.self){index in
                                    if let ms=scene.runs[index].p95Ms {
                                        LineMark(x:.value("Run",index+1),y:.value("p95 in ms",ms)).foregroundStyle(Color.signal)
                                        PointMark(x:.value("Run",index+1),y:.value("p95 in ms",ms)).foregroundStyle(scene.runs[index].pass ? Color.signal:Color.red)
                                    }
                                }
                            }.chartXAxis(.hidden).frame(height:100)
                        }
                        DisclosureGroup("Latest capture") {
                            if let n=latest.p50Ms{LabeledContent("Median",value:String(format:"%.1f ms",n))}
                            if let n=latest.p99Ms{LabeledContent("99th percentile",value:String(format:"%.1f ms",n))}
                            if let n=latest.drawCalls{LabeledContent("Draw calls",value:n.formatted())}
                            if let n=latest.gcAllocBytes{LabeledContent("GC allocation",value:n.formatted()+" bytes")}
                            Text(date(latest.tsMs),format:.dateTime.month().day().hour().minute())
                        }.font(.caption)
                    }.padding(.vertical,3)
                }
            }
            ForEach(perf.builds.indices,id:\.self){i in
                let target=perf.builds[i]
                if let build=target.builds.last {
                    LabeledContent(target.target+" player",value:build.ok ? build.sizeBytes.map{ByteCountFormatter.string(fromByteCount:$0,countStyle:.file)} ?? "Built":"Build failed")
                }
            }
            if !perf.alerts.isEmpty{
                DisclosureGroup("Recent alerts"){
                    ForEach(perf.alerts.indices,id:\.self){i in
                        Text(perf.alerts[i].alert).font(.callout)
                    }
                }
            }
            NavigationLink("Compare previous runs"){WorkerToolLibrary(initial:"perf_history")}
        } header:{Text("Performance")} footer:{Text("p95 shows the frame time that 95% of frames met or beat. Lower times are faster.")}
    }
    @ViewBuilder private func crashView(_ list:DesktopReport.Crashes)->some View{
        let open=list.groups.filter{$0.status=="open"}.sorted{$0.hits>$1.hits}
        Section {
            LabeledContent("Open crash groups",value:String(open.count))
            ForEach(open.indices,id:\.self){index in
                let crash=open[index]
                DisclosureGroup {
                    LabeledContent("Occurrences",value:String(crash.hits))
                    LabeledContent("Reports",value:String(crash.count))
                    LabeledContent("Last seen",value:date(crash.lastMs).formatted(date:.abbreviated,time:.shortened))
                    ForEach(crash.topFrames.indices,id:\.self){i in
                        let frame=crash.topFrames[i]
                        VStack(alignment:.leading,spacing:4){
                            Text(frame.method)
                            if let path=frame.path {Text(path+(frame.line.map{" · Line "+String($0)} ?? "")).foregroundStyle(.secondary)}
                        }.font(.caption.monospaced()).textSelection(.enabled)
                    }
                    Text("Signature\n"+crash.signature).font(.caption.monospaced()).textSelection(.enabled)
                } label:{Text(crash.title).font(.callout.bold())}
            }
            if list.total>list.groups.count {Text("Showing the newest \(list.groups.count) of \(list.total) groups before filtering.").font(.caption)}
            NavigationLink("Filter crash reports"){ WorkerToolLibrary(initial:"crash_list") }
        } header:{Text("Crash triage")} footer:{Text("Up to five project frames per group. Raw logs stay on your desktop.")}
    }
}

struct ProjectLibrary:View {
    @EnvironmentObject private var studio:Studio
    @State private var items:[WorkspaceLibraryItem]=[]
    @State private var loaded=""
    @State private var skipped=0
    @State private var search=""
    @State private var filter="all"
    @State private var page=40
    @State private var showingAdd=false
    @State private var error:String?
    private var version:String { (studio.space?.scope ?? "")+"."+(studio.space?.head.digest ?? "") }
    private var shown:[WorkspaceLibraryItem] {
        items.filter{ item in
            (filter=="all"||item.kind==filter) && (search.isEmpty || ([item.title,item.key,item.attribution]+item.tags).joined(separator:" ").localizedCaseInsensitiveContains(search))
        }.sorted{$0.title.localizedStandardCompare($1.title) == .orderedAscending}
    }
    var body:some View {
        List {
            Section {
                Label(studio.workspaceName,systemImage:"folder.fill").font(.headline)
                Text("Reuse assets and code in this workspace. Everyone with repository access can see these copies. On desktop, use Workspace → Share with project to bring over a kit or a complete asset with its sidecars.")
                    .font(.footnote).foregroundStyle(.secondary)
                Button {showingAdd=true} label:{Label("Add an asset",systemImage:"plus.circle.fill")}
                    .disabled(studio.space==nil)
            }
            if loaded != version {ProgressView("Checking library files…")}
            else {
                if let error {Text(error).foregroundStyle(.red)}
                if skipped>0 {Label("\(skipped) items couldn’t be verified. Pull to refresh before using them.",systemImage:"exclamationmark.triangle").foregroundStyle(.orange).font(.footnote)}
                if !items.isEmpty {
                    Section {
                        Picker("Show",selection:$filter){
                            Text("All items").tag("all")
                            ForEach((WorkspaceLibraryItem.types+["kit"]).filter{kind in items.contains{$0.kind==kind}},id:\.self){kind in
                                Text(WorkspaceLibraryItem.labels(kind)).tag(kind)
                            }
                        }
                        ForEach(shown.prefix(page)){item in
                            NavigationLink {LibraryDetail(item:item)} label:{
                                HStack(spacing:14) {
                                    Image(systemName:item.icon).font(.title2).frame(width:32).foregroundStyle(.tint)
                                    VStack(alignment:.leading,spacing:4) {
                                        Text(item.title).font(.headline).lineLimit(2)
                                        Text(WorkspaceLibraryItem.labels(item.kind)+" · "+ByteCountFormatter.string(fromByteCount:Int64(item.total),countStyle:.file)).font(.caption).foregroundStyle(.secondary)
                                        if !item.tags.isEmpty {Text(item.tags.joined(separator:" · ")).font(.caption).lineLimit(1)}
                                    }
                                }.padding(.vertical,4)
                            }
                        }
                        if shown.count>page {Button("Show more"){page+=40}}
                        if shown.isEmpty {Text("No matches. Clear the search or change the filter.").foregroundStyle(.secondary)}
                    } header:{Text("\(shown.count) of \(items.count) items")}
                } else if skipped==0 && error==nil {
                    Section {
                        Label("Your project library is empty",systemImage:"square.stack.3d.up")
                        Text("Start with an image, model, animation or sound. Adding a copy here won’t import it into Unity.").font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
        }
        .navigationTitle("Project library")
        .searchable(text:$search,prompt:"Name, tag, license or credit")
        .sheet(isPresented:$showingAdd){NavigationStack {LibraryAdd()}.environmentObject(studio)}
        .task(id:version){await load()}
        .refreshable {await studio.sync();await load()}
    }
    private func load()async {
        let expected=version
        guard let space=studio.space else{loaded=expected;error="Sync your project to see its library.";return}
        do {
            let sources=WorkspaceLibraryItem.candidates(space)
            guard sources.count<=2000 else{throw Issue.oversized}
            let link=try await studio.client()
            var rows:[WorkspaceLibraryItem]=[],invalid=0
            for entry in sources {
                try Task.checkCancellation()
                guard expected==version else{return}
                do {
                    guard let size=entry.blob?.size,size<=262144 else{throw Issue.oversized}
                    let bytes=try await link.contents(entry,in:space)
                    rows.append(try WorkspaceLibraryItem.parse(bytes,entry:entry,in:space))
                } catch Issue.account {throw Issue.account}
                catch {invalid+=1}
            }
            guard !Task.isCancelled,expected==version else{return}
            items=rows;skipped=invalid;loaded=expected;error=nil
            if !rows.contains(where:{$0.kind==filter}) {filter="all"}
        } catch {
            if !Task.isCancelled,expected==version {items=[];skipped=0;loaded=expected;self.error=error.localizedDescription}
        }
    }
}

private struct LibraryDetail:View {
    @EnvironmentObject var studio:Studio
    let item:WorkspaceLibraryItem
    @State private var asking=false
    @State private var base:Workspace?
    @State private var namespace:String?
    @State private var sending=false
    @State private var sent=false
    @State private var message:String?
    private var fresh:Bool {studio.space.map{item.current(in:$0)} ?? false}
    private var kit:Bool {item.kind=="kit"}
    private var label:String {kit ? "Install script kit":"Copy to staging"}
    private var rows:[ResultItem] {
        item.files.map{ResultItem(id:"file/"+$0.path,name:($0.path as NSString).lastPathComponent,source:.project($0),detail:$0.path)}
    }
    private func preview(_ row:ResultItem)->some View {
        let catalog=JobArtifacts(tool:nil,summary:nil,items:rows,deleted:[],scope:item.scope,files:Dictionary(uniqueKeysWithValues:item.files.map{($0.path,$0)}))
        let store=ArtifactFiles {
            guard fresh else {throw Issue.stale}
            return try await studio.client()
        }
        return ArtifactDetail(item:row,catalog:catalog,files:store)
    }
    var body:some View {
        List {
            Section {
                Label(WorkspaceLibraryItem.labels(item.kind),systemImage:item.icon).font(.headline)
                if !item.attribution.isEmpty {Text(item.attribution).font(.subheadline).textSelection(.enabled)}
                if !item.tags.isEmpty {Text(item.tags.joined(separator:" · ")).foregroundStyle(.secondary)}
                LabeledContent("Library ID",value:item.key).font(.caption).textSelection(.enabled)
            }
            if fresh {
                Section("Preview and inspect"){
                    ForEach(rows){row in
                        NavigationLink {preview(row)} label:{Label(row.name,systemImage:"doc.viewfinder").lineLimit(2)}
                    }
                }
                if item.role != nil {
                    Section {
                        if let message {Text(message).font(.footnote).foregroundStyle(sent ? Color.green:Color.orange)}
                        if !sent{
                            Button {
                                base=studio.space;namespace=studio.profile?.namespace;asking=true
                            } label:{Label(label,systemImage:kit ? "shippingbox":"tray.and.arrow.down")}
                            .disabled(sending)
                        }
                        if sending {ProgressView("Submitting…")}
                        Text(kit ? "Unity Systems will add these files to Assets/_Project/Scripts/Shared. Edited scripts are kept. Review any unfamiliar code before installation and compile afterward." : "The selected specialist copies the files into _Staging/cloud. The game stays unchanged. During an approved run the agent can also submit the asset to your review queue.")
                            .font(.footnote).foregroundStyle(.secondary)
                    } header:{Text("Run in \(studio.workspaceName)")}
                }
            } else {Text("This item changed. Go back and reopen its latest version.").foregroundStyle(.orange)}
        }
        .navigationTitle(item.title).navigationBarTitleDisplayMode(.inline)
        .confirmationDialog(label+"?",isPresented:$asking,titleVisibility:.visible){
            Button(kit ? "Install in this project":"Copy to staging"){Task{await submit()}}
            Button("Cancel",role:.cancel){}
        } message:{Text("\(item.title) · \(item.files.count) files · \(studio.workspaceName)\n"+(kit ? "Code will be added to the shared game project.":"This creates a staged copy in the repository."))}
    }
    private func submit()async{
        guard !sending,!sent else{return}
        sending=true
        defer {sending=false}
        do {
            guard let base,let profile=studio.profile,fresh,base.head==studio.space?.head,profile.namespace==namespace else {throw Issue.stale}
            let api=try await studio.client()
            let bytes=try await api.toolDirectory()
            guard let tools=try JSONSerialization.jsonObject(with:bytes) as? [[String:Any]],
                  tools.contains(where:{$0["role"] as? String==item.role&&($0["tool"] as? String)==item.tool&&($0["available"] as? Bool)==true}) else {throw Issue.disabledPreview}
            guard fresh,base.head==studio.space?.head,profile.namespace==studio.profile?.namespace else {throw Issue.stale}
            let draft=try item.task(in:base,commit:profile.commit)
            try await studio.submitTask(draft)
            sent=true
            message=studio.snapshot.outbox.contains(where:{$0.id==draft.id}) ? "Waiting for delivery. Check Sync.":"Submitted. Follow the job in Studio."
        }catch {message=error.localizedDescription}
    }
}

private struct LibraryAdd:View {
    @EnvironmentObject var studio:Studio
    @Environment(\.dismiss) private var dismiss
    @State private var file:URL?
    @State private var selected:Entry?
    @State private var filename=""
    @State private var kind=""
    @State private var name=""
    @State private var license=""
    @State private var credit=""
    @State private var tags=""
    @State private var picking=false
    @State private var confirm=false
    @State private var saving=false
    @State private var error:String?
    @State private var snapshot:Workspace?
    @State private var identity=""
    @State private var scope=""
    var body:some View {
        Form {
            Section("Source") {
                Button {picking=true} label:{Label("Choose from Files",systemImage:"folder")}
                NavigationLink {
                    LibraryPicker {selected=$0;file=nil;choose(($0.path as NSString).lastPathComponent)}
                } label:{Label("Choose a project file",systemImage:"square.stack.3d.up")}
                if !filename.isEmpty {Text(selected?.path ?? filename).font(.footnote).textSelection(.enabled)}
                Text("Choose a single image, sound, model or animation up to 256 MiB. Use the desktop to share multi-file assets together.").font(.caption).foregroundStyle(.secondary)
            }
            if !kind.isEmpty {
                Section("Library details") {
                    TextField("Display name",text:$name)
                    Picker("Kind",selection:$kind) {
                        ForEach(WorkspaceLibraryItem.suggestedKinds(filename),id:\.self){type in Text(WorkspaceLibraryItem.labels(type)).tag(type)}
                    }
                    TextField("Tags, separated by commas",text:$tags)
                }
                Section("Rights and attribution"){
                    TextField("License or usage rights",text:$license)
                    TextField("Creator or credit line",text:$credit)
                    Text("Describe the actual rights you have, such as your own work or the license supplied by the creator. These details stay with the asset.").font(.caption).foregroundStyle(.secondary)
                }
                Section {
                    Button("Add to \(studio.workspaceName)") {
                        snapshot=studio.space;confirm=true
                    }.disabled(license.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty || !WorkspaceLibraryItem.validName(name)||saving)
                    if saving {ProgressView("Saving verified copy…")}
                    Text("The new copy and its attribution will be visible to everyone with repository access.").font(.footnote).foregroundStyle(.secondary)
                }
            }
            if let error {Text(error).foregroundStyle(.orange)}
        }.disabled(saving)
        .navigationTitle("Add to library").navigationBarTitleDisplayMode(.inline)
        .toolbar {ToolbarItem(placement:.cancellationAction){Button("Cancel"){dismiss()}.disabled(saving)}}
        .interactiveDismissDisabled(saving)
        .onAppear {if identity.isEmpty{identity=studio.profile?.namespace ?? "";scope=studio.space?.scope ?? ""}}
        .fileImporter(isPresented:$picking,allowedContentTypes:[.data]) { result in
            do {let url=try result.get();file=url;selected=nil;choose(url.lastPathComponent)}
            catch {self.error=error.localizedDescription}
        }
        .confirmationDialog("Add this file to the shared repository?",isPresented:$confirm,titleVisibility:.visible) {
            Button("Add to project library"){Task{await save()}}
            Button("Cancel",role:.cancel){}
        } message:{Text("\(filename)\n\(studio.workspaceName) · \(license)\nPlease confirm you can share this file here.")}
    }
    private func choose(_ filename:String) {
        self.filename=filename
        name=(filename as NSString).deletingPathExtension
        license="";credit="";tags=""
        guard WorkspaceLibraryItem.validName(filename),WorkspaceLibraryItem.validName(name),let type=WorkspaceLibraryItem.suggestedKinds(filename).first else{
            kind="";error="Choose a supported asset with a simple filename, such as Orchard.glb, Apple.png or Chime.wav.";return
        }
        kind=type;error=nil
    }
    private func save()async{
        guard !saving else{return}
        saving=true
        defer {saving=false}
        do{
            guard let snapshot,scope==snapshot.scope,scope==studio.space?.scope,snapshot.head==studio.space?.head,
                  identity==studio.profile?.namespace else{throw Issue.stale}
            _=try await studio.write(in:snapshot){api in
                try await api.publishLibraryItem(source:selected,url:file,name:name,kind:kind,license:license,credit:credit,tags:tags,in:snapshot)
            }
            dismiss()
        }catch Issue.conflict {
            error="The item already exists or the workspace changed. Check the library and refresh before trying again."
        }catch {self.error=error.localizedDescription}
    }
}

private struct LibraryPicker:View {
    @EnvironmentObject var studio:Studio
    @Environment(\.dismiss) private var dismiss
    @State private var query=""
    @State private var limit=60
    let choose:(Entry)->Void
    private var assets:[Entry]{
        (studio.space?.visible ?? []).filter{row in
            !row.path.hasPrefix(WorkspaceLibraryItem.root) && !WorkspaceLibraryItem.suggestedKinds(row.path).isEmpty &&
            (query.isEmpty || row.path.localizedCaseInsensitiveContains(query))
        }
    }
    var body:some View {
        List {
            if assets.isEmpty {Text("No matching project assets. Choose from Files to upload one.")}
            ForEach(assets.prefix(limit)){entry in
                Button {
                    choose(entry)
                    dismiss()
                } label:{
                    VStack(alignment:.leading,spacing:3) {
                        Text((entry.path as NSString).lastPathComponent).lineLimit(2)
                        Text(entry.path).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                    }
                }
            }
            if assets.count>limit {Button("Show more"){limit+=60}}
        }.navigationTitle("Project files").searchable(text:$query,prompt:"Search folders and filenames")
    }
}

/// Both the workflow row and an expanded notification open this same decision.
struct TaskPickup:View {
    @EnvironmentObject var studio:Studio
    let feed:String
    let run:DesktopActivity.Run
    let task:DesktopActivity.Step
    let offer:Pickup
    @State private var working=false
    @State private var message:String?
    @State private var confirm=false
    @State private var confirmReturn=false
    private var job:Job? {offer.job.flatMap{studio.snapshot.jobs[$0]}}
    var body:some View {
        VStack(alignment:.leading,spacing:8) {
            Label(studio.desktopName(feed),systemImage:"desktopcomputer").font(.caption)
            if let job {
                NavigationLink {Detail(id:job.id)} label:{Label("Cloud pickup · "+job.statusLabel,systemImage:"cloud")}
                if ["done","failed","cancelled"].contains(job.state) && job.recovery?.pending != true {
                    Button("Return to "+studio.desktopName(feed)){confirmReturn=true}
                        .confirmationDialog("Have you reviewed the cloud result? The selected desktop will continue this task from its own checkout. Reconcile any changed files first.",isPresented:$confirmReturn,titleVisibility:.visible){
                            Button("Return after review"){Task{await send(job)}}
                        }
                }
            } else {
                Text("Interrupted · cloud can use the last shared checkpoint. Changes saved only on the desktop are unavailable.").font(.footnote).foregroundStyle(.secondary)
                if let brief=task.brief,!brief.isEmpty {DisclosureGroup("Task brief"){Text(brief).font(.callout)}}
                Button(offer.id==nil ? "Pick up in cloud" : "Check cloud pickup"){confirm=true}
                    .confirmationDialog("Continue only “\(task.title)” in the cloud? Checkpoint \(studio.space?.head.revision ?? 0) will be used. Completed tasks stay complete.",isPresented:$confirm,titleVisibility:.visible){
                        Button("Start cloud pickup"){Task{await send(nil)}}
                    }
            }
            if working {ProgressView()}
            if let message {Text(message).font(.footnote)}
        }.buttonStyle(.borderless).disabled(working)
    }
    private func send(_ returning:Job?) async {
        guard !working,let base=studio.space else{return}
        working=true;defer{working=false}
        do {
            let api=try await studio.client()
            let devices=try await api.desktops(in:base)
            guard studio.space?.scope==base.scope else{throw Issue.stale}
            let current=devices.first(where:{$0.id==feed && $0.sourceValid})?.pickups?.first(where:{$0.attempt==offer.attempt})
            if let returning {
                // The first return removes the offer. An explicit retry can
                // still recover its exact receipt after a dropped response.
                guard current == nil || (current?.id==offer.id && current?.input==offer.input
                    && current?.commitref==offer.commitref) else {throw Issue.stale}
                try await api.returnPickup(offer,feed:feed,job:returning,in:base)
                guard studio.space?.scope==base.scope else {throw Issue.stale}
                message="Return recorded. Waiting for "+studio.desktopName(feed)+" to sync."
            } else {
                guard let offered=current else {throw Issue.stale}
                let latest=try await api.workspace(named:studio.workspaceName,previous:base)
                guard latest.head==base.head,studio.space?.head==base.head,studio.space?.scope==base.scope else {throw Issue.stale}
                _=try await api.pickup(offered,feed:feed,run:run,task:task,in:base)
                message="Cloud pickup received."
            }
        } catch {message="Couldn’t confirm the handoff. Refresh this run and check its owner before retrying."}
        await studio.sync();await studio.pollDesktops();await studio.refreshReviewIndex()
    }
}

struct InterruptedTasks:View {
    @EnvironmentObject var studio:Studio
    let source:String?
    private struct Item:Identifiable {
        let feed:String
        let run:DesktopActivity.Run
        let step:DesktopActivity.Step
        let offer:Pickup
        var id:String { feed+"/"+offer.attempt }
    }
    private var rows:[Item] {
        var result=[Item]()
        for feed in studio.verifiedReviews?.desktop ?? [] {
            if let source,source != feed.feed {continue}
            guard let device=studio.devices.first(where:{$0.id==feed.id && $0.sourceValid}),let offers=device.pickups else{continue}
            for run in feed.items {
                for step in run.tasks {
                    guard let attempt=step.attempt,let offer=offers.first(where:{$0.attempt==attempt}) else{continue}
                    result.append(Item(feed:feed.id,run:run,step:step,offer:offer))
                }
            }
        }
        return result
    }
    var body:some View {
        List {
            ForEach(rows) { row in
                Section {
                    Text(row.step.title).font(.headline)
                    TaskPickup(feed:row.feed,run:row.run,task:row.step,offer:row.offer)
                } header:{Text(row.run.displayTitle)}
            }
            Section {NavigationLink("Check all workflows"){WorkflowBoard()}}
            footer:{Text("Only confirmed interruptions are listed. A sleeping or unreachable desktop keeps ownership until the interruption is verified.")}
        }.navigationTitle("Task pickup")
        .refreshable{await studio.sync();await studio.pollDesktops();await studio.refreshReviewIndex()}
    }
}

struct DesktopTaskSummary:View {
    @EnvironmentObject private var studio:Studio
    let run:DesktopActivity.Run
    let feed:String
    let task:DesktopActivity.Step
    let current:Bool
    private var activity: String {
        if task.pausing == true { return "Pausing" }
        if task.manualPause == true { return "Paused" }
        if run.manualPause==true && ["pending","ready"].contains(task.status) {return "Paused"}
        if let hold=task.recovery {return hold.title}
        switch task.status {
        case "running": return task.publicWait ?? "Working"
        case "failed": return "Needs you · failed"
        case "awaiting-review": return "Needs you · review"
        case "done" where task.execution != nil: return "Output verified"
        case "pending", "ready":
            let pending=(task.deps ?? []).filter { id in !run.tasks.contains { $0.id==id && $0.status=="done" } }
            let titles=pending.map { id in run.tasks.first(where:{$0.id==id})?.title ?? id }
            return titles.isEmpty ? "Queued" : "Waiting for "+titles.joined(separator:", ")
        default: return task.status.capitalized
        }
    }
    var body:some View {
        DisclosureGroup {
            VStack(alignment:.leading,spacing:9) {
                Text(task.id).font(.caption.monospaced())
                if run.manualPause != true,let reason=task.publicWait {
                    Label(reason,systemImage:"clock").font(.callout).foregroundStyle(.secondary)
                }
                if let brief=task.brief,!brief.isEmpty {Text(brief)}
                if let deps=task.deps,!deps.isEmpty { Text("Depends on "+deps.joined(separator:", ")).font(.caption) }
                if task.status=="done",let proof=task.execution {
                    Label("Recorded evidence",systemImage:"checkmark.seal").font(.subheadline.weight(.semibold))
                    Text("Input "+proof.base+" → Output "+proof.output).font(.caption.monospaced())
                    if !proof.inputs.isEmpty { Text("Predecessors "+proof.inputs.joined(separator:", ")).font(.caption.monospaced()) }
                    Text("Changed paths \(proof.paths) · Assets \(proof.assets)").font(.caption)
                    Text(proof.runs.isEmpty ? "No Unity runs recorded for this task" : "Passed · "+proof.runs.joined(separator:" · ")).font(.caption)
                    if run.mergeBlocked {Text("Output recorded. The combined merge is blocked.").font(.caption).foregroundStyle(.orange)}
                }
                Text("Recorded failures \(task.attempts) · Current retry count \(task.retries)").font(.caption)
                Text(task.status=="done" ? "Completion summary" : task.status=="failed" ? "Failure details" : "Latest result").font(.headline)
                if let text=task.summary,!text.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty {
                    Text(text)
                } else {
                    Text(["done","failed","cancelled"].contains(task.status) ? "No summary was saved for this task." : "No result recorded yet.").foregroundStyle(.secondary)
                }
                ForEach(Array((task.history ?? []).enumerated()),id:\.offset) { _,point in
                    Text(point.label+" · "+point.commitID).font(.caption.monospaced())
                    Text(Date(timeIntervalSince1970:Double(point.stamp)/1000),style:.relative).font(.caption2)
                }
            }.textSelection(.enabled)
            if let scope=studio.space?.scope,["running","failed"].contains(task.status) {
                TaskExecutionCheck(studio:studio,scope:scope,feed:feed,idea:run.id,task:task.id)
            }
            if current { DesktopWorkflowControl(run:run,feed:feed,task:task) }
            if let offer=studio.devices.first(where:{$0.feed==feed})?.pickups?.first(where:{$0.attempt==task.attempt}) {
                TaskPickup(feed:feed,run:run,task:task,offer:offer)
            }
        } label:{
            VStack(alignment:.leading,spacing:5) {
                Text(task.title).font(.subheadline.weight(.medium))
                Text(task.role+" · "+activity).font(.caption)
                if run.manualPause != true,let hold=task.recovery {RecoveryNotice(hold:hold)}
            }
        }
    }
}

struct DesktopWorkflowControl:View {
    @EnvironmentObject private var studio:Studio
    @EnvironmentObject private var account:AccountCloud
    @State private var saved:DesktopControlIntent?
    @State private var loaded=false
    @State private var absent=false
    @State private var retrying=false
    @State private var forgetting=false
    let run:DesktopActivity.Run
    let feed:String
    let task:DesktopActivity.Step?
    @State private var sending=false
    @State private var confirming=false
    @State private var receipt:DesktopDevice.Receipt?
    @State private var error:String?
    private var device:DesktopDevice? {studio.devices.first{$0.feed==feed}}
    private var deleting:Bool {!run.unfinished && run.gate != "awaiting-approval"}
    private var endLabel:String {deleting ? "Delete workflow":"Cancel workflow"}
    private var store:DesktopControlStore? {
        guard let owner=account.owner,account.workspace===studio else{return nil}
        return studio.controlStore(owner:owner,feed:feed,idea:run.id,task:task?.id)
    }
    private var route:DesktopControlIntent.Route? {
        guard let store,let session=device?.session,let phone=account.studioDevice else{return nil}
        let current=DesktopControlIntent.Route(owner:store.owner,project:store.project,phone:phone,scope:store.scope,feed:feed,session:session)
        return current.valid ? current:nil
    }
    private var key:String {
        let parts=[account.owner,account.studioDevice,studio.profile?.project,studio.space?.scope,feed,device?.session,run.id,task?.id]
        return studio.foregroundEpoch.uuidString + parts.compactMap{$0}.joined(separator:"/")
    }
    private var enabled:Bool {loaded && route != nil && device?.ready==true && !sending && studio.onlineFeeds.contains(feed)}
    private func sendable(_ intent:DesktopControlIntent)->Bool {
        guard route==intent.route,let device,studio.onlineFeeds.contains(feed),
              let current=studio.verifiedReviews?.desktop.first(where:{$0.id==feed})?.items.first(where:{$0.id==run.id}),
              current.controlRevision==run.controlRevision else{return false}
        return intent.canSend(device,run:current,task:task?.id)
    }
    var body:some View {
        Group {
            if let saved {recovery(saved).disabled(sending)}
            else {normal}
            if sending {ProgressView("Checking desktop request…").font(.footnote)}
            if let receipt {Text((device?.confirmed(receipt) ?? receipt).message).font(.footnote)}
            if let error {Text(error).font(.footnote).foregroundStyle(.secondary)}
        }.buttonStyle(.borderless).task(id:key) {await restore()}
    }
    @ViewBuilder private var normal:some View {
        if task==nil {
            WorkflowFilm(idea:run.id,feed:feed).id(feed + "/" + run.id + "/" + (studio.space?.scope ?? ""))
        }
        if let scope = studio.space?.scope, !run.tasks.isEmpty {
            NavigationLink {
                AgentCheckpointReview(scope: scope, feed: feed, idea: run.id, task: task?.id)
            } label: {
                Label(task == nil ? "Agent checkpoints" : "Checkpoints for this task", systemImage: "clock.arrow.circlepath")
            }
        }
        Group {
            if run.controlRevision != nil,device?.pauseVersion==1 {
                if let task {
                    if task.manualPause==true || ["pending","ready","running"].contains(task.status) && task.pausing != true {
                        Button(task.manualPause==true ? "Resume task":"Pause task") { send(task.manualPause==true ? "resume-task":"pause-task") }
                        if run.manualPause==true {Text("The run is still paused.").font(.caption)}
                    }
                } else {
                    if run.gate=="approved" && (run.manualPause==true || run.unfinished) {
                        Button(run.manualPause==true ? "Resume run":"Pause run") {send(run.manualPause==true ? "resume-workflow":"pause-workflow")}
                    }
                    if ["approved","rejected","cancelled","planning-failed","awaiting-approval"].contains(run.gate) {
                        Button(endLabel,role:.destructive) {confirming=true}
                            .alert(endLabel+" on "+studio.shortDeviceName(feed)+"?",isPresented:$confirming){
                                Button(endLabel,role:.destructive){send(deleting ? "delete-workflow":"cancel-workflow")}
                                Button("Keep run",role:.cancel){}
                            } message:{
                                Text((deleting ? "Remove this run from history on connected devices.":"Stop unfinished work and keep completed tasks.")+" Project files and commits will be kept.")
                            }
                    }
                }
            } else if task==nil,device?.connected==true {
                Text("Reopen this desktop with MAGS 43 or later for workflow controls.").font(.footnote)
            }
        }.disabled(!enabled)
        if run.controlRevision != nil,device?.pauseVersion==1,route==nil,!sending {
            Text("Reconnect to this desktop and refresh your account to control this workflow.").font(.footnote)
        }
    }
    @ViewBuilder private func recovery(_ intent:DesktopControlIntent)->some View {
        let action=DesktopDevice.Receipt(id:"",op:intent.body["op"] ?? "",state:"queued").action
        Text(action+" · Saved on this phone").font(.subheadline.bold())
        if intent.route != route {
            Text("The phone or desktop session changed. Check the workflow on the original desktop. This phone won’t resend the request.").font(.footnote)
        } else {
            if absent {
                if sendable(intent) {
                    Text("The service has no record of this request. You can send the same request again.").font(.footnote)
                    Button("Retry same request…"){retrying=true}
                        .confirmationDialog(action+" on "+studio.desktopName(feed)+"?",isPresented:$retrying,titleVisibility:.visible) {
                            Button(action,role:["delete-workflow","cancel-workflow"].contains(intent.body["op"] ?? "") ? .destructive:nil) {
                                start(intent,retry:true)
                            }
                            Button("Keep saved",role:.cancel){}
                        } message:{Text("MAGS will check the receipt again before sending the original request.")}
                } else {
                    Text("No receipt found. Reconnect and refresh. If the workflow has changed, review it before starting a new request.").font(.footnote)
                }
            }
            Button("Check saved request") {start(intent,checkOnly:true)}
        }
        Button("Forget saved request…",role:.destructive) {forgetting=true}
            .confirmationDialog("Forget this request on this phone?",isPresented:$forgetting,titleVisibility:.visible) {
                Button("Forget saved request",role:.destructive) {
                    do {
                        guard let store,saved==intent else{throw Issue.stale}
                        try store.clear(intent)
                        saved=nil;error=nil;absent=false;receipt=nil
                    } catch {self.error="Couldn’t clear the saved request. Refresh and try again."}
                }
                Button("Keep saved",role:.cancel){}
            } message:{Text("This won’t cancel an accepted request. Check the desktop before making another change.")}
    }
    private func restore() async {
        loaded=false;absent=false;receipt=nil;error=nil;saved=nil;sending=false
        guard let store else{return}
        do {
            saved=try store.read()
            loaded=true
            if let saved,saved.route==route {
                sending=true
                await complete(saved,checkOnly:true,retry:false)
            }
        } catch {self.error="Couldn’t read a saved desktop request. Unlock this phone and refresh."}
    }
    private func send(_ op:String) {
        guard enabled,saved==nil,let device,let route,let store else{return}
        do {
            let intent=try DesktopControlIntent.make(op,route:route,run:run,task:task?.id,device:device)
            guard sendable(intent) else{throw Issue.stale}
            try store.reserve(intent)
            saved=intent
            start(intent)
        } catch {self.error="Couldn’t save this request. Refresh the workflow before trying again."}
    }
    private func start(_ intent:DesktopControlIntent,checkOnly:Bool=false,retry:Bool=false) {
        guard !sending,intent==saved,route==intent.route,!retry || absent else{return}
        sending=true
        Task {await complete(intent,checkOnly:checkOnly,retry:retry)}
    }
    private func complete(_ intent:DesktopControlIntent,checkOnly:Bool,retry:Bool) async {
        let identity=key
        defer {if identity==key {sending=false}}
        error=nil;absent=false
        func current()throws {
            guard !Task.isCancelled,key==identity,route==intent.route,saved==intent,
                  let store,try store.read()==intent else{throw Issue.stale}
        }
        do {
            try current()
            let api=try await studio.client()
            try current()
            var result:DesktopDevice.Receipt?
            if checkOnly || retry {
                let status=try await api.workflowStatus(intent,route:intent.route)
                try current()
                switch status {
                case .absent:
                    receipt=nil
                    if checkOnly {absent=true;return}
                case .found(let existing):result=existing
                }
            }
            if result==nil {
                guard !checkOnly,sendable(intent),let device else{throw Issue.stale}
                result=try await api.controlWorkflow(intent,route:intent.route,run:run,task:task?.id,device:device)
                try current()
            }
            guard let result,let store else{throw Issue.invalid}
            receipt=result
            if result.state != "queued" {
                try store.clear(intent)
                saved=nil
            }
        } catch {
            guard identity==key,!Task.isCancelled else{return}
            switch error {
            case let conflict as ActionConflict:
                guard conflict.rejected==intent.body["id"],conflict.operation==intent.body["op"],
                      let text=studio.conflictMessage(conflict,feed:feed) else{return}
                self.error=text
                // Only this first, definitely rejected send can be discarded.
                // An earlier timed-out attempt may still be in flight.
                if !retry,!checkOnly,let store,(try? store.clear(intent)) != nil {saved=nil}
            case Issue.conflict:self.error="Another request may be pending. Check recent desktop requests. Nothing was retried."
            case Issue.server(400),Issue.server(404),Issue.server(422):
                self.error="This service can’t verify the request. Check the desktop and update MAGS before retrying."
            default:self.error="Couldn’t confirm the request. Reconnect and check the saved request before taking another action."
            }
        }
        guard !Task.isCancelled,identity==key,!checkOnly else{return}
        await studio.pollDesktops()
        guard identity==key else{return}
        await studio.sync()
        guard identity==key else{return}
        await studio.refreshReviewIndex()
    }
}

private struct CloudWorkflowFilm:View {
    @EnvironmentObject private var studio:Studio
    let idea:String
    @State private var selected=""
    private var feeds:[String] {
        let known=(studio.verifiedReviews?.desktop ?? []).map { $0.id }
        return Set(known+studio.devices.map { $0.feed }).sorted()
    }
    var body:some View {
        let available=feeds
        if available.isEmpty {
            WorkflowFilm(idea:idea,feed:FilmSource.shared).id(idea+"/"+(studio.space?.scope ?? ""))
        } else {
            let feed=available.contains(selected) ? selected : (available.first(where:{studio.onlineFeeds.contains($0)}) ?? available[0])
            Picker("Desktop source",selection:Binding(get:{feed},set:{selected=$0})) {
                ForEach(available,id:\.self) { id in
                    Text(studio.desktopName(id)+(studio.onlineFeeds.contains(id) ? "" : " · Offline")).tag(id)
                }
            }.onAppear {if selected.isEmpty {selected=feed}}
            WorkflowFilm(idea:idea,feed:feed).id(feed+"/"+idea+"/"+(studio.space?.scope ?? ""))
        }
    }
}

private struct WorkflowFilm:View {
    @EnvironmentObject private var studio:Studio
    let idea:String,feed:String
    @State private var info:FilmFeed?
    @State private var busy=false
    @State private var paid=false
    @State private var message:String?
    @State private var player:AVPlayer?
    @State private var file:URL?
    @State private var visible=false
    @State private var expanded=false
    private var device:DesktopDevice? {studio.devices.first{$0.feed==feed}}
    private var processing:Bool {["requested","queued","rendering"].contains(info?.cut?.state ?? "")}
    @State private var includeUnity=true
    @State private var cloud=true
    @State private var length="short"
    @State private var style="mixed"
    @State private var narrator="auto"
    @State private var picks:[String:Set<String>]=[:]
    private var cloudFeed:String {idea.hasPrefix("cloud-") ? FilmSource.shared:feed}
    private var anchor:String {cloudFeed+"/"+idea}
    private var sources:[FilmSource] {
        guard let index=studio.verifiedReviews else {return []}
        let items=FilmSource.catalog(index).filter {cloud || $0.feed==feed || $0.feed==FilmSource.shared}
        return items.filter{$0.id==anchor}+items.filter{$0.id != anchor}
    }
    private var selected:[FilmSource] {sources.filter{$0.id==anchor || picks[$0.id] != nil}}
    private func selectedSteps(_ row:FilmSource)->[FilmSource.Step] {
        guard let ids=picks[row.id],!ids.isEmpty else {return row.tasks}
        return row.tasks.filter{ids.contains($0.id)}
    }
    private var charLimit:String {["short":"1,600","medium":"4,000","long":"9,500","deep":"18,000"][length] ?? ""}
    private var validSelection:Bool {
        let items=selected
        guard items.first?.id==anchor,items.count<=32,items.flatMap({selectedSteps($0)}).count<=256 else {return false}
        for (key,ids) in picks {
            guard let row=items.first(where:{$0.id==key}),ids.isSubset(of:Set(row.tasks.map(\.id))) else {return false}
        }
        return true
    }
    private var canStart:Bool {
        info?.capable==true && !busy && !processing && validSelection &&
            (cloud || (info?.composer==true && device?.ready==true && studio.onlineFeeds.contains(feed)))
    }
    @ViewBuilder private func sourceRow(_ row:FilmSource)->some View {
        let active=row.id==anchor || picks[row.id] != nil
        let chosen=picks[row.id] ?? []
        DisclosureGroup {
            if row.id != anchor {
                Button(active ? "Remove run":"Include entire run"){
                    if active {picks.removeValue(forKey:row.id)} else {picks[row.id]=[]}
                }
            }
            if !row.tasks.isEmpty {
                Button("All tasks"){picks[row.id]=[]}.disabled(active && chosen.isEmpty)
                ForEach(row.tasks) { step in
                    Button {
                        var ids=chosen
                        if ids.contains(step.id){ids.remove(step.id)}else{ids.insert(step.id)}
                        if ids.isEmpty && row.id != anchor {picks.removeValue(forKey:row.id)}else{picks[row.id]=ids}
                    } label:{
                        Label(step.title,systemImage:chosen.contains(step.id) ? "checkmark.circle.fill":"circle")
                    }
                }
            }
        } label:{
            VStack(alignment:.leading){
                Text(row.title).lineLimit(2)
                Text((row.feed==FilmSource.shared ? "Cloud":studio.desktopName(row.feed))+" · "+(active ? (chosen.isEmpty ? "All tasks":"\(chosen.count) selected"):"Tap to add")).font(.caption)
            }
        }
    }
    @ViewBuilder private var composer:some View {
        Picker("Generate and render",selection:$cloud) {
            Text("Cloud").tag(true)
            if feed != FilmSource.shared {Text(studio.desktopName(feed)).tag(false)}
        }.disabled(busy)
        Picker("Length",selection:$length){
            Text("Short · 45 sec").tag("short")
            Text("Medium · 3 min").tag("medium")
            Text("Long · 8 min").tag("long")
            Text("In depth · 15 min").tag("deep")
        }
        Picker("Generated visuals",selection:$style){
            Text("Mixed").tag("mixed")
            Text("Technical diagrams").tag("technical")
            Text("Playful animation").tag("playful")
            Text("Studio art").tag("studio")
        }
        Picker("ElevenLabs v4 voice",selection:$narrator) {
            Text("Auto · match the cut").tag("auto")
            Text("Liam · energetic").tag("liam")
            Text("Laura · playful").tag("laura")
            Text("Alice · clear").tag("alice")
            Text("George · warm").tag("george")
        }
        Text("One narrator for the whole video. Delivery changes with the story.").font(.footnote)
        DisclosureGroup("Runs and tasks · \(selected.count) runs") {
            Text("Choose a task to focus on it. Choose All tasks to include the full run.").font(.footnote)
            ForEach(sources){row in sourceRow(row)}
        }
        Toggle("Unity footage and game assets",isOn:$includeUnity)
        if includeUnity {
            Text(cloud ? "Uses matching playtest frames and art already synced to this workspace. For live footage, choose a desktop running the game.":"Play the feature in Unity before tapping Render. MAGS samples the Game view, then checks saved playtests, materials and art.").font(.footnote)
        }
        Text(cloud ? "Sends selected task notes to your private workspace. The cloud can finish while your desktops are offline.":"Renders on the selected computer. Leave MAGS open until the video syncs.").font(.footnote)
        if !validSelection {Text("Refresh Runs or narrow the selection to 32 runs and 256 tasks.").font(.footnote)}
        if info?.capable==false || (!cloud && info?.composer != true) {
            Text(cloud ? "Cloud renderer unavailable. Refresh to reconnect.":"Open MAGS 47 and its updated sync adapter on the desktop.").font(.footnote)
        }
    }
    var body:some View {
        DisclosureGroup(isExpanded:$expanded) {
            if let cut=info?.cut {
                if cut.state=="ready" {
                    if let player {
                        VideoPlayer(player:player).aspectRatio(16/9,contentMode:.fit).accessibilityLabel("Run devlog")
                        if let file {ShareLink(item:file){Label("Share video",systemImage:"square.and.arrow.up")}}
                    } else {
                        Button { Task {await download(cut)} } label:{
                            Label("Watch · "+String(Int(cut.duration ?? 0))+"s · "+(cut.voice ?? ""),systemImage:"play.fill")
                        }.disabled(busy)
                    }
                } else if cloud && cut.awaitingVerification {
                    Label("Cloud video result could not be verified. MAGS will check this render again.",systemImage:"clock.badge.exclamationmark").font(.footnote)
                        .accessibilityIdentifier("film.receipt-pending")
                } else if processing {
                    Label((cut.state=="rendering" ? "Rendering · ":"Queued · ")+(cloud ? "Cloud":studio.desktopName(feed)),systemImage:"clock")
                } else {Text("The render stopped. A new request is needed.").font(.footnote)}
            }
            if let message {Text(message).font(.footnote)}
            if busy {ProgressView()}
            Button("Refresh video status"){Task {await refresh()}}.disabled(busy)

            composer
            Button("Render with ElevenLabs v4…") {paid=true}.disabled(!canStart)
                .confirmationDialog("Send the script and delivery cues to ElevenLabs v4 and use up to \(charLimit) characters of voice credits?",isPresented:$paid) {
                    Button("Render with voice") {Task {await refresh("narrate")}}
                    Button("Cancel",role:.cancel){}
                }
        } label:{Label("Devlog video",systemImage:"film")}
        .buttonStyle(.borderless)
        .onAppear{visible=true}
        .onDisappear {visible=false;clear()}
        .onChange(of:cloud){_,_ in clear();info=nil;picks=[:];message=nil}
        .task(id:"\(expanded)-\(cloud)"){
            guard expanded else {clear();return}
            while !Task.isCancelled {
                await refresh()
                do {try await Task.sleep(for:.seconds(processing ? 6:25))}catch{return}
            }
        }
    }
    private func clear(){
        player?.pause();player=nil
        if let file {try? FileManager.default.removeItem(at:file)}
        file=nil
    }
    @MainActor private func refresh(_ mode:String?=nil) async {
        guard !busy,let scope=studio.space?.scope,mode==nil || canStart else {return}
        busy=true;defer{busy=false}
        do {
            let target=cloud,session=device?.session
            let items=selected
            let options=FilmOptions(length:length,style:style,sources:items.map{FilmOptions.Selection(idea:$0.idea,tasks:(picks[$0.id] ?? []).sorted())},unity:includeUnity,narrator:narrator)
            let steps=items.flatMap{selectedSteps($0)}
            let entries=(cloud && mode != nil && includeUnity) ? studio.space?.visible ?? []:[]
            let media=entries.isEmpty ? []:await Task.detached(priority:.userInitiated){MovieSnapshot.visuals(entries,tasks:steps)}.value
            let snapshot=MovieSnapshot(title:items.map(\.title).joined(separator:" and "),tasks:steps,media:media)
            let api=try await studio.client()
            guard studio.space?.scope==scope,target==cloud,target || session==device?.session else {throw Issue.stale}
            let reply=try await api.film(idea,feed:target ? cloudFeed:feed,scope:scope,mode:mode,session:session,previous:info?.cut?.id,cloud:target,options:options,snapshot:snapshot)
            guard visible,studio.space?.scope==scope,cloud==target else {return}
            if reply.cut?.id != info?.cut?.id {clear()}
            info=reply;message=nil
        }catch{message="Couldn’t confirm the current video. Refresh before trying again."}
    }
    @MainActor private func download(_ cut:FilmFeed.Cut) async {
        guard !busy,let scope=studio.space?.scope else {return}
        busy=true;defer{busy=false}
        do {
            let api=try await studio.client()
            let path=try await api.movie(cut,scope:scope)
            guard visible,expanded,scope==studio.space?.scope,info?.cut?.id==cut.id else {
                try? FileManager.default.removeItem(at:path);return
            }
            clear();file=path;player=AVPlayer(url:path);message=nil
            try? AVAudioSession.sharedInstance().setCategory(.playback)
            player?.play()
        }catch{message="Couldn’t verify the movie. Refresh and try again."}
    }
}


/// Works with both older paired snapshots and structured incident reports.
private struct FailureReport: View {
    let nodes:[LiveNode]
    let retryable:Bool
    var complete:Bool?=true
    private func affected(_ id:String)->[LiveNode] {
        var seen:Set<String>=[id]
        var changed=true
        while changed {
            changed=false
            for n in nodes where !seen.contains(n.id) && !seen.isDisjoint(with:n.deps) {
                seen.insert(n.id)
                changed=true
            }
        }
        return nodes.filter { seen.contains($0.id) && $0.id != id && $0.status != "done" }
    }
    var body: some View {
        let progress=TaskGraphProgress(nodes:nodes,complete:complete)
        ForEach(nodes.filter { $0.status=="failed" || $0.status=="blocked" || ($0.status=="pending" && ($0.summary ?? "").contains("Automatic retry")) }) { node in
            let waiting=node.status=="pending"
            let report=(node.summary ?? "").trimmingCharacters(in:.whitespacesAndNewlines)
            let downstream=affected(node.id)
            Section {
                Label(node.title,systemImage:waiting ? "clock.arrow.circlepath":"exclamationmark.triangle")
                    .font(.headline).foregroundStyle(waiting ? Color.secondary:Color.orange)
                Text(node.role+" · "+node.id).font(.caption.monospaced()).foregroundStyle(.secondary)
                if !report.isEmpty {
                    TaskReport(node:node)
                } else {
                    Text("No failure reason was recorded. Check the last activity and the task’s saved checkpoints before retrying.")
                }
                if !report.contains("Proposed fix") && !waiting && !node.isJournalConflict {
                    if report.localizedCaseInsensitiveContains("MEMORY.md") && report.localizedCaseInsensitiveContains("conflict") {
                        Text("Check both sets of role notes against their common version. Keep independent additions and review any changed or removed lines before merging.")
                    } else if report.localizedCaseInsensitiveContains("Unity") && report.localizedCaseInsensitiveContains("queue") {
                        Text("Wait for the active Unity check to release its slot, then verify the saved changes in this task’s checkout.")
                    } else if retryable {
                        Text("Review the saved result, correct the reported cause and retry the unfinished steps.")
                    }
                }
                Text(progress.label+" · \(downstream.count) dependent tasks unfinished"+(progress.showsAll ? "" : " in this preview"))
                    .font(.footnote).foregroundStyle(.secondary)
                if !downstream.isEmpty {
                    DisclosureGroup("Affected tasks") {
                        ForEach(downstream) { child in
                            Text(child.title+" · "+child.status).font(.callout)
                        }
                    }
                }
            } header:{Text(waiting ? "Waiting to retry":"Why this stopped")}
        }
    }
}

#if DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE
// Drive the same views and handlers as the user. The simulator runner records
// a frame for each state. No platform events or SwiftUI taps are synthesized.
struct MergeSimulatorScreens:View {
    @StateObject private var simulator=MergeSimulator()
    var body:some View {
        NavigationStack(path:$simulator.path) {
            MacMergeReview(feed:simulator.feed,scope:simulator.scope,session:simulator.session,offer:simulator.initial)
                .navigationDestination(for:MergeSimulator.Screen.self){page in
                    switch page {
                    case .file:
                        MacMergeFile(change:simulator.detail.files[0],plan:simulator.detail,scope:simulator.scope)
                    case .repair:
                        List {
                            MergeRecovery(feed:simulator.feed,scope:simulator.scope,idea:simulator.idea,paused:false)
                        }.navigationTitle("Merge recovery").navigationBarTitleDisplayMode(.inline)
                    }
                }
        }
        .environmentObject(simulator).environmentObject(simulator.studio)
        .safeAreaInset(edge:.bottom) {
            Label("Offline fixture · Simulated Mac",systemImage:"iphone").font(.caption.bold())
                .frame(maxWidth:.infinity).padding(7).background(Color.chrome)
        }
        .task(id:simulator.path) {
            guard simulator.path.isEmpty,simulator.next=="away",let ticket=simulator.ticket else{return}
            let app=simulator.studio
            app.suspendDesktops()
            app.devices=[simulator.owner(receipt:.init(id:ticket,op:"merge",state:"stale"))]
            let hold=app.repairDecision(simulator.repair,feed:simulator.feed,scope:simulator.scope)
            precondition(app.repairRequests.isEmpty && hold.pending(on:app.devices.first))
            await simulator.capture("away",enabled:false,held:true)
            simulator.path=[.repair]
        }
    }
}

private extension MacMergeReview {
    func exerciseMerge() async {
        switch simulator.next {
        case "ready":
            precondition(enabled && detail?.head==simulator.detail.head && reviewed?.digest==offer.digest)
            await simulator.capture("ready",enabled:enabled)
            studio.devices=[simulator.owner(simulator.replacement)]
        case "changed":
            await decide()
            precondition(!enabled && !current && receipt==nil && !identity.pending(on:device))
            precondition(device?.merges?.items==[simulator.replacement] && detail?.head==simulator.detail.head)
            await simulator.capture("changed",enabled:enabled,reason:"integrationHead")
            simulator.path=[.file]
        default:break
        }
    }
}

private extension MergeRecovery {
    func exerciseRepair() async {
        guard let offer,offer==simulator.repair,verified?.stage=="review" else{return}
        expanded=revision;showAll=true;search=""
        let initial=simulator.next
        if initial=="review" {
            precondition(canSend && confirmation != nil && pendingApply==nil)
            await simulator.capture("review",enabled:canSend)
            approval=confirmation
            confirmApply()
            for _ in 0..<300 where request?.pending==true {try! await Task.sleep(for:.milliseconds(30))}
            precondition(request?.error != nil && request?.receipt==nil && pendingApply != nil && !canSend)
            await simulator.capture("lost",enabled:canSend,held:pendingApply != nil)
            simulator.path=[]
        } else if initial=="held",let ticket=simulator.ticket {
            precondition(request==nil && pendingApply != nil && !canSend)
            approval=confirmation
            confirmApply()
            precondition(request==nil && pendingApply != nil && !canSend)
            await simulator.capture("held",enabled:canSend,held:pendingApply != nil,reason:"wrongOperation")
            studio.devices=[simulator.owner(receipt:.init(id:ticket,op:"repair-apply",state:"stale"))]
            precondition(request==nil && pendingApply==nil && canSend)
            await simulator.capture("rejected",enabled:canSend,held:pendingApply != nil,reason:"exactStale")
        }
    }
}
#endif
