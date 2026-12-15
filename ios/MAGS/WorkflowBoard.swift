import SwiftUI
import Charts
import ImageIO
import UIKit

struct WorkflowBoard: View {
    enum Filter:String,CaseIterable { case all="All",review="Review",failed="Failed" }
    @State private var filter:Filter
    init(initial:Filter = .all) { _filter=State(initialValue:initial) }
    private var shownFlows:[WorkspaceWorkflow] {
        flows.filter { filter == .all || (filter == .review ? $0.value.needsReview : $0.value.gate=="failed") }
    }
    private func visibleRuns(_ feed:DesktopActivity) -> [DesktopActivity.Run] {
        let rows=feed.items.filter {
            filter == .all || (filter == .review ? $0.gate=="awaiting-approval" : $0.failed || $0.gate=="planning-failed")
        }
        return rows.sorted { a,b in
            if (a.gate=="awaiting-approval") != (b.gate=="awaiting-approval") { return a.gate=="awaiting-approval" }
            if a.failed != b.failed { return a.failed }
            return a.updated > b.updated
        }
    }
    private var shownJobs:[Job] {
        filter == .review ? studio.ready : studio.jobs.filter { $0.state=="failed" }
    }
    @EnvironmentObject var studio: Studio
    @State private var flows: [WorkspaceWorkflow] = []
    @State private var desktop: [DesktopActivity] = []
    @State private var backlog = SharedBacklog()
    @State private var checkpoint: Pointer?
    @State private var newItem = ""
    @State private var desktopRetry: String?
    @State private var removing: SharedBacklog.Item?
    @State private var priority = 3
    @State private var working = false
    @State private var message: String?
    private var current: Bool { checkpoint != nil && checkpoint == studio.space?.head }

    var body: some View {
        List {
            if let message { Text(message).font(.callout).textSelection(.enabled) }
            if !current { ProgressView("Syncing workflows…") }
            Picker("Show workflows",selection:$filter) {
                ForEach(Filter.allCases,id:\.self) { Text($0.rawValue).tag($0) }
            }.pickerStyle(.segmented)
            if filter == .all || filter == .review && studio.devices.contains(where:{$0.pendingReviews>0}) { DesktopControlSection(reviewsOnly:filter == .review) }
            if filter != .all && !shownJobs.isEmpty {
                Section("Service project jobs") {
                    ForEach(shownJobs) { job in
                        NavigationLink { Detail(id:job.id) } label: {
                            VStack(alignment:.leading,spacing:4) {
                                ServiceJobTitle(job:job)
                                Text(String(job.id.suffix(8))).font(.caption.monospaced()).foregroundStyle(.secondary)
                            }
                        }
                    }
                }
            }
            if current && filter != .all && shownFlows.isEmpty && shownJobs.isEmpty &&
                desktop.allSatisfy({visibleRuns($0).isEmpty}) &&
                (filter != .review || !studio.devices.contains(where:{$0.pendingReviews>0})) {
                ContentUnavailableView(filter == .review ? "No pending decisions" : "No failed runs",
                    systemImage:filter == .review ? "checkmark.circle" : "checkmark.seal",
                    description:Text("Pull down to check again."))
            }
            if filter == .all || !shownFlows.isEmpty { Section("Cloud workflows") {
                if flows.isEmpty && current { Text("No feature plans yet.").foregroundStyle(.secondary) }
                ForEach(shownFlows) { flow in
                    NavigationLink {
                        WorkflowDetail(flow: flow)
                    } label: {
                        VStack(alignment:.leading,spacing:5) {
                            Text(flow.value.blueprint.title)
                            Text(flow.value.stateLabel).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
            } }
            desktopList
            if filter == .all { Section("Backlog") {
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
            }.disabled(!current || working) }
        }
        .navigationTitle(filter == .review ? "Needs review" : filter == .failed ? "Failed runs" : "Workflows and backlog")
        .confirmationDialog("Remove this item from the shared backlog?",isPresented:Binding(get:{removing != nil},set:{if !$0 {removing=nil}}),presenting:removing) { item in
            Button("Remove from backlog",role:.destructive) { Task { await edit(item,retry:false) } }
        } message: { item in Text(item.prompt) }
        .refreshable { await studio.sync(); await studio.pollDesktops(); await load() }
        .task(id:studio.space?.head.digest) { await load() }
        .modifier(DesktopMonitor())
    }
    private func nameFor(_ feed:DesktopActivity) -> String {
        studio.devices.first(where:{$0.id==feed.id})?.name ?? "Desktop · "+String(feed.id.prefix(4)).uppercased()
    }
    private var desktopList: some View {
        ForEach(desktop) { feed in
            if !visibleRuns(feed).isEmpty {
                Section(nameFor(feed)) {
                    ForEach(visibleRuns(feed)) { run in
                        NavigationLink {
                            desktopDetail(run,feed:feed)
                        } label: {
                            VStack(alignment:.leading) { Text(run.title); Text(run.stateLabel).font(.caption) }
                        }
                    }
                }
            }
        }
    }
    private func desktopDetail(_ run:DesktopActivity.Run,feed:DesktopActivity) -> some View {
        let key=feed.id+"/"+run.id
        let showRetry=Binding<Bool>(get:{desktopRetry==key},set:{if !$0 {desktopRetry=nil}})
        return List {
            Text(run.stateLabel)
            if run.gate=="awaiting-approval" {
                if let scope=studio.space?.scope,let plan=run.plan {
                    DesktopReview(run:run,plan:plan,feed:feed.id,scope:scope)
                } else {
                    Label("Open this plan on the Mac. A complete review copy isn’t available here.",systemImage:"macbook")
                }
            }
            if run.tasks.contains(where: { $0.deps != nil }) {
                StoredTaskGraph(nodes: run.tasks.map { task in
                    LiveNode(id: task.id, title: task.title, role: task.role, status: task.status,
                             deps: task.deps ?? [], summary: task.summary)
                })
            }
            if run.canRetry {
                Button("Retry failed tasks on paired Mac") { desktopRetry=key }
                    .disabled(working || !current)
                    .confirmationDialog("Queue this retry for the paired desktop?",isPresented:showRetry,titleVisibility:.visible) {
                        Button("Queue retry") { Task { await retryDesktop(run,feed:feed.id) } }
                    }
            }
            if let message { Text(message).font(.callout) }
            ForEach(run.tasks) { task in
                VStack(alignment:.leading,spacing:4) {
                    Text(task.title)
                    Text(task.role+" · "+task.status.capitalized).font(.caption)
                    Text("Attempts: \(task.attempts) · Retries: \(task.retries)").font(.caption)
                }
            }
        }.navigationTitle(run.title)
    }
    private func load() async {
        guard let base = studio.space else { checkpoint=nil; return }
        do {
            let api = try await studio.client()
            async let list = api.sharedBacklog(in:base)
            let index=try await studio.reviews(in:base)
            let items=try await list
            try Task.checkCancellation()
            guard studio.space?.scope == base.scope, studio.space?.head == base.head else { return }
            backlog=items; flows=index.cloud; desktop=index.desktop; checkpoint=base.head
        } catch is CancellationError { }
        catch { if !Task.isCancelled { message=error.localizedDescription; checkpoint=nil } }
    }
    private func retryDesktop(_ run:DesktopActivity.Run,feed:String) async {
        guard current,!working,let base=studio.space else { return }
        working=true
        defer { working=false }
        do {
            let api=try await studio.client()
            guard studio.space?.scope==base.scope && studio.space?.head==base.head else { throw Issue.stale }
            let state=try await api.retryDesktop(run,feed:feed,in:base)
            message=state=="queued" ? "Retry queued for the paired desktop. It will run when Studio is connected." : "Desktop retry started."
        } catch { message=error.localizedDescription }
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
            message="Planning request queued. Follow it in Studio."
        } catch { message=error.localizedDescription }
    }
}

struct WorkflowDetail: View {
    @EnvironmentObject var studio: Studio
    let flow: WorkspaceWorkflow
    @State private var feedback=""
    @State private var action: String?
    @State private var reviewing: WorkflowRecord.Execution.AssetReview?
    @State private var message: String?
    @State private var working=false
    @State private var sent=false
    private var data: WorkflowRecord { flow.value }
    var body: some View {
        List {
            Section {
                Text(data.blueprint.title).font(.title2.bold())
                Text(data.stateLabel).foregroundStyle(Color.signal)
                Text(data.blueprint.summary)
            }
            if !data.blueprint.tasks.isEmpty {
                StoredTaskGraph(nodes: data.blueprint.tasks.map { task in
                    let execution = data.execution?.tasks.first { $0.id == task.id }
                    return LiveNode(id: task.id, title: task.title, role: task.role, status: execution?.state ?? "planned",
                                    deps: task.deps, summary: execution?.summary ?? task.detail)
                })
            }
            Section("Tasks") {
                ForEach(data.blueprint.tasks) { t in
                    VStack(alignment:.leading,spacing:5) {
                        Text(t.title).bold()
                        Text(t.role).font(.caption.monospaced())
                        Text(t.detail)
                        if !t.deps.isEmpty { Text("Depends on "+t.deps.joined(separator:", ")).font(.caption) }
                        if let state=data.execution?.tasks.first(where:{$0.id==t.id}) {
                            Text(state.state.capitalized).font(.caption)
                            if let attempts=state.attempts { Text("Attempts: \(attempts)").font(.caption) }
                            if let summary=state.summary, !summary.isEmpty { Text(summary).textSelection(.enabled) }
                        }
                    }
                }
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
                    Text(data.gate=="applied" ? "Included in the applied result." : data.gate=="discarded" ? "Discarded with the result." : "Applying this workflow also saves these follow-ups. Discarding it leaves them out.")
                }
            }
            if data.canRetry {
                Button("Retry failed tasks") { action="retry" }.disabled(working || sent)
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
            if data.gate=="awaiting-asset-review", let reviews=data.execution?.reviews, !reviews.isEmpty {
                Section("Assets for your review") {
                    TextField("Feedback for a revision or rejection",text:$feedback,axis:.vertical).lineLimit(2...6)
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
                            Button("Accept asset") { reviewing=review; action="asset-accept" }
                            Button("Send asset back") { reviewing=review; action="asset-send-back" }.disabled(feedback.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
                            Button("Reject asset",role:.destructive) { reviewing=review; action="asset-reject" }.disabled(feedback.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
                        }
                    }
                }.disabled(working || sent)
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
                Section("Merge decision") {
                    Button("Apply changes to project") { action="apply" }
                    Button("Discard proposed changes",role:.destructive) { action="discard" }
                }.disabled(working || sent)
            }
            if data.gate=="awaiting-approval" {
                Section("Your decision") {
                    Button("Accept blueprint") { action="approve" }
                    TextField("Feedback or reason",text:$feedback,axis:.vertical).lineLimit(2...6)
                    Button("Request revision") { action="revise" }.disabled(feedback.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
                    Button("Reject blueprint",role:.destructive) { action="reject" }.disabled(feedback.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
                }.disabled(working || sent)
            }
            if let message { Text(message).font(.callout) }
        }
        .navigationTitle("Feature blueprint")
        .confirmationDialog("Submit this decision for the displayed blueprint?",isPresented:Binding(get:{action != nil},set:{ if !$0 { action=nil } }),titleVisibility:.visible) {
            if let choice=action { Button(confirmation(choice)) { Task { await decide(choice) } } }
        }
    }
    private func confirmation(_ choice:String) -> String {
        switch choice {
        case "retry": return "Retry failed tasks and their cancelled dependents"
        case "approve": return "Accept and queue workflow"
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
            let reason=choice=="approve" ? "Accept the displayed blueprint." : feedback
            let input: String
            if choice.hasPrefix("asset-") {
                guard data.gate=="awaiting-asset-review", let hash=flow.entry.blob?.h, hash.isDigest,
                      let review=reviewing, let item=latest.value.execution?.reviews?.first(where:{$0.id==review.id}),
                      item.revision==review.revision, item.asset.hash==review.asset.hash else { throw Issue.stale }
                let verb=String(choice.dropFirst(6)), note=feedback.trimmingCharacters(in:.whitespacesAndNewlines)
                guard ["accept","reject","send-back"].contains(verb), verb=="accept" || (!note.isEmpty && note.utf8.count<=4000) else { throw Issue.invalid }
                input="review asset \(flow.id) \(hash) \(item.id) \(verb)"+(verb=="accept" ? "" : ": "+note)
            } else if choice=="retry" {
                guard latest.value.canRetry, let hash=flow.entry.blob?.h, hash.isDigest else { throw Issue.stale }
                input="retry workflow "+flow.id+" "+hash
            } else if ["apply","discard"].contains(choice) {
                guard data.gate=="ready-for-review", let hash=flow.entry.blob?.h, hash.isDigest else { throw Issue.stale }
                input=choice+" workflow "+flow.id+" "+hash
            } else {
                input=try data.command(action:choice,original:flow.id,note:reason)
            }
            let draft=try ProjectTool(role:"studio",tool:"codex").draft(input:input,space:base,commit:p.commit)
            try await studio.submitTask(draft)
            sent=true; message="Decision queued. Return to Workflows for the synced result."
        } catch { message=error.localizedDescription }
    }
}

struct DesktopMonitor: ViewModifier {
    @EnvironmentObject private var studio: Studio
    @Environment(\.scenePhase) private var phase
    func body(content: Content) -> some View {
        content.task(id:phase == .active ? studio.space?.scope : nil) {
            guard phase == .active else { return }
            await studio.monitorDesktops()
        }
    }
}

struct DesktopStatusLine:View {
    @EnvironmentObject private var studio:Studio
    var body:some View {
        let active=studio.devices.filter(\.online)
        let pending=active.filter { $0.pendingReviews>0 }
        let label=studio.deviceError ? "Status unavailable" : studio.deviceCheck == nil ? "Checking…" :
            active.isEmpty ? "No Mac connected" : active.count==1 ? active[0].label+" connected" : "\(active.count) desktops connected"
        HStack {
            Label("Desktop",systemImage:"desktopcomputer")
            Spacer()
            VStack(alignment:.trailing,spacing:3) {
                Text(label).font(.callout).lineLimit(2).multilineTextAlignment(.trailing)
                    .foregroundStyle(active.isEmpty ? Color.secondary : .signal)
                if !pending.isEmpty {
                    Label(pending.allSatisfy { ($0.tool==nil || $0.tool?.local==true) && ($0.assets?.items.isEmpty ?? true) && ($0.merges?.items.isEmpty ?? true) } ? "Review on Mac" : "Review needed",systemImage:"hand.raised.fill")
                        .font(.caption.bold()).foregroundStyle(.orange)
                }
            }
        }
    }
}

private struct DesktopControlSection: View {
    let reviewsOnly:Bool
    @EnvironmentObject private var studio:Studio
    var body:some View {
        Section {
            if studio.devices.isEmpty && !reviewsOnly {
                DesktopStatusLine()
                Text("Open the same workspace in MAGS on your Mac and reconnect Project sync. Keep the Mac awake while it runs.")
                    .font(.callout).foregroundStyle(.secondary)
                Button("Check connection") { Task { await studio.pollDesktops() } }
            }
            ForEach(studio.devices.filter { !reviewsOnly || $0.pendingReviews>0 }) { device in
                VStack(alignment:.leading,spacing:8) {
                    Label(device.name,systemImage:"desktopcomputer").font(.headline)
                    HStack(spacing:6) {
                        Circle().fill(device.online ? Color.signal : Color.secondary).frame(width:8,height:8)
                        Text(device.online ? "Connected" : "Offline")
                        Text("· Last seen "+(Date().addingTimeInterval(-Double(device.age))).formatted(.relative(presentation:.numeric)))
                            .foregroundStyle(.secondary)
                    }.font(.caption)
                    if let last=device.last { Text(last.message).font(.callout) }
                }.padding(.vertical,4)
                if !reviewsOnly && !device.history.isEmpty {
                    NavigationLink {
                        MacReceiptList(feed:device.id,scope:studio.space?.scope ?? "")
                    } label: { Label("Recent requests",systemImage:"clock.arrow.circlepath") }
                }
                if let scope=studio.space?.scope {
                    if let merges=device.merges {
                        ForEach(merges.items){offer in
                            NavigationLink {
                                MacMergeReview(feed:device.feed,scope:scope,session:device.session ?? "",offer:offer)
                            } label:{
                                VStack(alignment:.leading,spacing:5) {
                                    Label("Review merge",systemImage:"arrow.triangle.merge").foregroundStyle(.orange)
                                    Text(offer.id).font(.callout.bold())
                                    Text("Inspect changes before merging on this Mac.").font(.caption).foregroundStyle(.secondary)
                                }
                            }
                        }
                        if merges.local>0 {
                            Label("Review on Mac · \(merges.local) pending. Check local edits, team approval and branch changes. Older or restricted reviews stay on the Mac.",systemImage:"lock.shield")
                                .font(.callout).foregroundStyle(.orange)
                        }
                    }
                    if let assets=device.assets {
                        ForEach(assets.items) { asset in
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
                        if assets.local>0 {
                            Label("\(assets.local) asset reviews need the Mac. The files are missing, sensitive, too large, or require a local decision.",systemImage:"lock.shield")
                                .font(.callout).foregroundStyle(.orange)
                        }
                    }
                    if let prompt=device.tool {
                        if prompt.local==true {
                            Label("A tool needs review on the Mac. Its complete arguments can’t be shown here.",systemImage:"lock.shield")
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
                    } label: { Label("Start workflow on Mac",systemImage:"play.circle") }
                    .disabled(!device.ready) }
                }
            }
        } header: { Text("Paired desktops") } footer: {
            Text("MAGS relays requests through your signed-in workspace. The selected Mac runs Codex with its own project and tools. Cloud tasks still run when the Mac is offline.")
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
                    Text("Up to eight requests from the past week. A confirmation means the Mac received your decision. Check Live workflows for task results.")
                }
                NavigationLink("Live workflows and agent output") { LiveWorkflows() }
            } else {
                ContentUnavailableView("Mac history unavailable",systemImage:"desktopcomputer",description:Text("Open the same workspace and pull down to refresh."))
            }
        }
        .navigationTitle("Recent requests")
        .navigationBarTitleDisplayMode(.inline)
        .modifier(DesktopMonitor())
        .refreshable { await studio.pollDesktops() }
    }
}

private struct DesktopReceiptLine: View {
    let receipt:DesktopDevice.Receipt
    let device:DesktopDevice?
    var body:some View {
        let result=device?.confirmed(receipt) ?? receipt
        VStack(alignment:.leading,spacing:5) {
            Text(result.message)
            Text("Request "+String(result.id.prefix(6))).font(.caption.monospaced()).foregroundStyle(.secondary)
            if result.state=="queued" && device?.online != true {
                Text("The Mac is offline or status is unavailable. Check Recent requests before resending.").font(.caption).foregroundStyle(.orange)
            }
        }
    }
}

private struct DesktopBrief:View {
    @EnvironmentObject private var studio:Studio
    let feed,scope,name:String
    @State private var prompt=""
    @State private var confirm=false
    @State private var sending=false
    @State private var message:String?
    @State private var receipt:DesktopDevice.Receipt?
    @State private var ticket=UUID()
    private var device:DesktopDevice? { studio.space?.scope==scope ? studio.devices.first(where:{$0.id==feed}):nil }
    private var valid:Bool { !prompt.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty && prompt.utf8.count<=8192 }
    var body:some View {
        Form {
            Section("Run on") {
                Label(name,systemImage:"desktopcomputer")
                Text(studio.space?.scope==scope ? studio.workspaceName : "Workspace changed")
                Text(device?.online==true ? "Connected through MAGS" : "Desktop unavailable").foregroundStyle(.secondary)
            }
            Section {
                TextField("Describe a feature, desired behavior and checks…",text:$prompt,axis:.vertical)
                    .lineLimit(5...14).disabled(sending || receipt != nil)
                    .onChange(of:prompt) { _,_ in ticket=UUID();message=nil }
                if prompt.utf8.count>8192 { Text("Shorten the brief to 8 KB.").foregroundStyle(.orange) }
            } header: { Text("Feature brief") } footer: {
                Text("The Mac drafts a blueprint and runs its review. You can approve it here before implementation starts.")
            }
            if let receipt {
                Section {
                    DesktopReceiptLine(receipt:receipt,device:device)
                    NavigationLink("Live workflows and agent output") { LiveWorkflows() }
                }
            } else {
                Button("Start planning on Mac") { confirm=true }
                    .disabled(!valid || sending || device?.ready != true)
                    .confirmationDialog("Start planning on "+name+"?",isPresented:$confirm,titleVisibility:.visible) {
                        Button("Send to Mac") { Task { await send() } }
                    } message: { Text("Uses Codex on this Mac in "+studio.workspaceName+".") }
            }
            if let message { Text(message).foregroundStyle(.orange) }
        }
        .navigationTitle("New desktop workflow")
        .navigationBarTitleDisplayMode(.inline)
        .modifier(DesktopMonitor())
    }
    private func send() async {
        guard !sending,receipt==nil,let selected=device,selected.ready,valid,let base=studio.space,base.scope==scope else { return }
        sending=true
        defer { sending=false }
        do {
            let api=try await studio.client()
            guard studio.space?.scope==scope,selected.session==device?.session else { throw Issue.stale }
            receipt=try await api.runOnDesktop(selected,in:base,id:ticket,prompt:prompt)
            message=nil
        } catch { message="Couldn’t confirm delivery. Check desktop status and retry this brief if needed." }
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
                    Label("This call was answered, changed or closed. Return to Workflows to check the latest request.",systemImage:"clock")
                } else if device?.ready != true {
                    ProgressView("Waiting for the Mac to confirm its previous request…")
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
        .modifier(DesktopMonitor())
        .confirmationDialog(choice == .allowTool ? "Allow this call once?" : "Decline this call?",
            isPresented:Binding(get:{choice != nil},set:{ if !$0 { choice=nil } }),titleVisibility:.visible,presenting:choice) { action in
            Button(action == .allowTool ? "Allow once" : "Decline",role:action == .allowTool ? nil : .destructive) {
                Task { await decide(action) }
            }
        } message: { _ in Text(prompt.title+" on "+(device?.name ?? "the paired Mac")) }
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
        } catch { message="Couldn’t confirm the decision. Check the Mac status before trying again." }
        await studio.pollDesktops()
    }
}

private struct DesktopReview: View {
    @EnvironmentObject private var studio:Studio
    let run:DesktopActivity.Run
    let plan:DesktopCard
    let feed,scope:String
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
    var body:some View {
        Section("Review on iPhone") {
            Text(plan.card.summary).textSelection(.enabled)
            ForEach(Array(plan.card.tasks.enumerated()),id:\.offset) { _,step in
                VStack(alignment:.leading,spacing:5) {
                    Text(step.title).font(.headline)
                    Text(step.role+" · "+step.id).font(.caption).foregroundStyle(.secondary)
                    Text(step.detail).font(.callout).textSelection(.enabled)
                    if !step.deps.isEmpty { Text("After "+step.deps.joined(separator:", ")).font(.caption) }
                }.padding(.vertical,3)
            }
            ForEach(plan.card.constraints ?? [],id:\.self) { Text($0) }
            ForEach(plan.card.risks ?? [],id:\.self) { Label($0,systemImage:"exclamationmark.triangle") }
            if let review=run.review {
                DisclosureGroup("Complete blueprint") {
                    Text(pretty(review)).font(.system(.caption,design:.monospaced)).textSelection(.enabled)
                }
            }
        }
        Section {
            if let receipt {
                DesktopReceiptLine(receipt:receipt,device:device)
            } else if let device, device.online {
                Button("Approve and run on Mac") { choice = .approve }
                    .disabled(sending || !device.ready || !feedback.isEmpty)
                if device.supportsReview {
                    DisclosureGroup("Request changes or reject") {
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
                    Text("Update MAGS and reconnect the Mac to request revisions here.").font(.caption).foregroundStyle(.secondary)
                }
            } else { Text("Reconnect this Mac to approve the plan.").foregroundStyle(.secondary) }
            if let message { Text(message).foregroundStyle(.orange) }
        }
        .confirmationDialog(choice == .approve ? "Approve and run on the Mac?" : choice == .revise ? "Send feedback to the Mac?" : "Reject this plan?",
            isPresented:Binding(get:{choice != nil},set:{if !$0 { choice=nil }}),titleVisibility:.visible,presenting:choice) { action in
            Button(action == .approve ? "Approve and run" : action == .revise ? "Request revision" : "Reject plan",role:action == .reject ? .destructive : nil) {
                Task { await decide(action) }
            }
        } message: { action in
            Text(action == .approve ? "This starts work in the Mac’s project branches using its last local commit. Uncommitted edits aren’t included. Merge review stays separate." :
                action == .revise ? "The Mac will revise the blueprint and wait for your approval again." : "The Mac will close this blueprint without starting its tasks.")
        }
        .modifier(DesktopMonitor())
    }
    private func pretty(_ text:String)->String {
        guard let object=try? JSONSerialization.jsonObject(with:Data(text.utf8)),
              let data=try? JSONSerialization.data(withJSONObject:object,options:[.prettyPrinted,.sortedKeys]) else { return text }
        return String(decoding:data,as:UTF8.self)
    }
    private func decide(_ action:DesktopDecision) async {
        guard !sending,receipt==nil,let selected=device,selected.ready,let base=studio.space,base.scope==scope else { return }
        sending=true
        defer { sending=false }
        do {
            let api=try await studio.client()
            guard studio.space?.scope==scope,selected.session==device?.session else { throw Issue.stale }
            receipt=try await api.runOnDesktop(selected,in:base,id:ticket,approve:run,decision:action,feedback:feedback)
            message=nil
        } catch { message="Couldn’t confirm this decision. Check the latest plan and desktop status." }
        await studio.pollDesktops()
    }
}

// The Mac owns the pending decision. Project checkpoints only supply preview
// bytes. An import requires the same live offer and a verified complete set.
private struct MacAssetReview: View {
    @EnvironmentObject private var studio:Studio
    let feed,scope,session:String
    let asset:MacAsset
    let detail:MacAsset.Detail
    @State private var catalog:JobArtifacts?
    @State private var files:ArtifactFiles?
    @State private var loading=false
    @State private var sending=false
    @State private var feedback=""
    @State private var problem:String?
    @State private var choice:DesktopDecision?
    @State private var ticket=UUID()
    @State private var receipt:DesktopDevice.Receipt?
    @State private var checked=0
    @State private var attempt=0
    @State private var thumbnail:UIImage?
    private var device:DesktopDevice? {
        studio.space?.scope==scope ? studio.devices.first(where:{$0.id==feed && $0.session==session}) : nil
    }
    private var current:Bool { device?.online==true && device?.assets?.items.contains(asset)==true }
    private var enabled:Bool { current && device?.ready==true && !sending && receipt==nil }
    private var validNote:Bool { !feedback.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty && feedback.utf8.count<=4000 }
    private var total:Int { detail.files.reduce(0) { $0+$1.size } }
    private var amount:String { ByteCountFormatter.string(fromByteCount:Int64(total),countStyle:.file) }
    private var title:String { detail.assetId ?? (detail.files[0].path as NSString).lastPathComponent }
    private var fullReport:String {
        guard let json=try? JSONSerialization.jsonObject(with:Data(asset.body.utf8)),
              let bytes=try? JSONSerialization.data(withJSONObject:json,options:[.sortedKeys,.prettyPrinted,.withoutEscapingSlashes]) else {return asset.body}
        return String(decoding:bytes,as:UTF8.self)
    }
    var body: some View {
        List {
            Section {
                Label(device?.name ?? "Mac disconnected",systemImage:"desktopcomputer")
                Text(title).font(.headline).textSelection(.enabled)
                Text(detail.kindTitle+" · Revision "+String(detail.revision)+" · "+amount).foregroundStyle(.secondary)
                Text(detail.branch+" · "+String(detail.head.prefix(8))).font(.caption.monospaced()).textSelection(.enabled)
                if !detail.notes.isEmpty { Text(detail.notes) }
                if let note=detail.feedback,!note.isEmpty { Text("Previous feedback").font(.caption.bold());Text(note) }
                if let receipt { DesktopReceiptLine(receipt:receipt,device:device) }
                else if !current {
                    Label("The Mac, asset or branch changed. Open the latest request before deciding.",systemImage:"clock").foregroundStyle(.orange)
                }
            }
            if current && receipt==nil {
                Section {
                    if let catalog,let files {
                        if let thumbnail,let item=catalog.items.first {
                            NavigationLink { ArtifactDetail(item:item,catalog:catalog,files:files) } label: {
                                Image(uiImage:thumbnail).resizable().scaledToFit().frame(maxWidth:.infinity,maxHeight:224)
                                    .accessibilityLabel("Open "+item.name)
                            }
                        }
                        ForEach(catalog.items) { item in
                            NavigationLink { ArtifactDetail(item:item,catalog:catalog,files:files) } label: {
                                VStack(alignment:.leading,spacing:4) {
                                    Text(item.name)
                                    Text(item.detail).font(.caption.monospaced()).foregroundStyle(.secondary)
                                }
                            }
                        }
                        Label(catalog.items.count == 1 ? "File verified" : "All "+String(catalog.items.count)+" files verified",systemImage:"checkmark.shield").foregroundStyle(Color.signal)
                    } else if loading {
                        ProgressView("Verifying files · \(checked) of \(detail.files.count)",value:Double(checked),total:Double(detail.files.count))
                    } else {
                        Button("Load and verify "+amount) {attempt+=1}
                    }
                    DisclosureGroup("Complete review and file hashes") {
                        Text(verbatim:fullReport).font(.caption.monospaced()).textSelection(.enabled)
                    }
                } header: { Text("Files to import") } footer: {
                    Text("Tap a file to inspect it. The paths show where the Mac will import the files on the agent’s branch.")
                }
                if let problem { Text(problem).foregroundStyle(.orange) }
                Section {
                    Button("Accept and import on Mac") {choice = .importAsset}
                        .disabled(!enabled || catalog==nil || !feedback.isEmpty)
                    DisclosureGroup("Send back or reject") {
                        TextField("What should change, or why reject it?",text:$feedback,axis:.vertical)
                            .lineLimit(3...10).disabled(sending).onChange(of:feedback) { _,_ in ticket=UUID() }
                        if !feedback.isEmpty {
                            Text(validNote ? "Clear this note to accept the current revision." : "Add a reason up to 4,000 bytes.").font(.caption).foregroundStyle(.secondary)
                        }
                        Button("Ask the agent to revise") { choice = .reviseAsset }.disabled(!enabled || !validNote)
                        Button("Reject asset",role:.destructive) { choice = .rejectAsset }.disabled(!enabled || !validNote)
                    }
                } footer: {
                    Text("Import creates a commit on this role’s branch and may refresh Unity. Merging it into your game is a separate decision.")
                }
            }
        }
        .navigationTitle("Review asset")
        .navigationBarTitleDisplayMode(.inline)
        .modifier(DesktopMonitor())
        .task(id:attempt) {
            if current && catalog==nil && (total<=12*1024*1024 || attempt>0) {await verify()}
        }
        .confirmationDialog("Confirm your asset decision",isPresented:Binding(get:{choice != nil},set:{if !$0 {choice=nil}}),titleVisibility:.visible,presenting:choice) { action in
            Button(action == .importAsset ? "Import verified files" : action == .reviseAsset ? "Send to agent" : "Reject asset",role:action == .rejectAsset ? .destructive : nil) {
                Task {await decide(action)}
            }
        } message: { action in
            Text(action == .importAsset ? "Import \(detail.files.count) \(detail.files.count == 1 ? "file" : "files") for \(title) on \(detail.branch)? Existing assets are protected." : "Send this feedback to the Mac for \(title)?\n\n"+feedback)
        }
    }
    private func verify() async {
        guard !loading,current,let base=studio.space else{return}
        loading=true;checked=0;problem=nil
        defer {loading=false}
        do {
            let name=studio.workspaceName
            guard try Workspace.scope(for:name)==base.scope else {throw Issue.stale}
            let tree=try detail.treeName(project:name)
            let link=try await studio.client()
            let workspace=try await link.workspace(named:tree)
            let entries=try detail.matchingFiles(in:workspace)
            let rows=zip(entries,detail.files).map { e,f in
                ResultItem(id:"file/"+e.path,name:(e.path as NSString).lastPathComponent,source:.project(e),detail:f.destination)
            }
            let result=JobArtifacts(tool:nil,summary:nil,items:rows,deleted:[],scope:workspace.scope,
                                    files:Dictionary(uniqueKeysWithValues:entries.map{($0.path,$0)}))
            let store=ArtifactFiles {
                guard studio.space?.scope==base.scope else {throw Issue.stale}
                return try await studio.client()
            }
            for item in rows {
                try Task.checkCancellation()
                guard current else {throw Issue.stale}
                let url=try await store.url(item,in:result)
                if checked==0,let source=CGImageSourceCreateWithURL(url as CFURL,nil),
                   let thumb=CGImageSourceCreateThumbnailAtIndex(source,0,[
                       kCGImageSourceCreateThumbnailFromImageAlways:true,
                       kCGImageSourceCreateThumbnailWithTransform:true,
                       kCGImageSourceThumbnailMaxPixelSize:640
                   ] as CFDictionary){thumbnail=UIImage(cgImage:thumb)}
                checked+=1
            }
            try Task.checkCancellation()
            guard current else {throw Issue.stale}
            catalog=result;files=store
        } catch {
            if !Task.isCancelled {problem="The agent branch hasn’t synced these exact files yet. Let the Mac finish syncing, then try again."}
        }
    }
    private func decide(_ action:DesktopDecision) async {
        guard enabled,let selected=device,let base=studio.space,
              action == .importAsset ? (catalog != nil && feedback.isEmpty) : validNote else {return}
        sending=true
        defer {sending=false}
        do {
            let link=try await studio.client()
            guard current,studio.space?.scope==base.scope else {throw Issue.stale}
            receipt=try await link.runOnDesktop(selected,in:base,id:ticket,decision:action,feedback:feedback,asset:asset)
            problem=nil
        } catch { problem="Couldn’t confirm the decision. Check Recent requests on this Mac before trying again." }
        await studio.pollDesktops()
    }
}

// Only a complete, verified diff can enable a local merge. Source code travels
// through the same immutable workspace object path as the synced project files.
private struct MacMergeReview: View {
    @EnvironmentObject private var studio:Studio
    let feed,scope,session:String
    let offer:MacMerge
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
    private var current:Bool { device?.online==true && device?.merges?.items.contains(offer)==true }
    private var enabled:Bool { current && device?.ready==true && reviewed != nil && !sending && receipt==nil }
    var body:some View {
        List {
            if let receipt { DesktopReceiptLine(receipt:receipt,device:device) }
            else if !current {
                Label("This review expired. Check the Mac connection and open the latest changes.",systemImage:"clock").foregroundStyle(.orange)
            }
            if let problem {
                Text(problem).foregroundStyle(.orange)
                if current && reviewed==nil { Button("Load again"){Task{await load()}} }
            }
            if let d=detail {
                Section {
                    Label(device?.name ?? "Mac disconnected",systemImage:"desktopcomputer")
                    Text(d.title).font(.headline).textSelection(.enabled)
                    VStack(alignment:.leading,spacing:6) {
                        Text(d.source+" · "+String(d.head.prefix(8))).foregroundStyle(.secondary)
                        Label(d.branch+" · "+String(d.base.prefix(8)),systemImage:"arrow.turn.down.right").foregroundStyle(Color.signal)
                    }.font(.caption.monospaced()).textSelection(.enabled)
                    LabeledContent("Files changed",value:String(d.files.count))
                    HStack {
                        Text("+\(d.files.reduce(0){$0+$1.insertions})").foregroundStyle(Color.signal)
                        Text("−\(d.files.reduce(0){$0+$1.deletions})").foregroundStyle(.red)
                        Spacer()
                        Text("\(d.tasks) tasks complete").foregroundStyle(.secondary)
                    }.font(.callout.monospacedDigit())
                    DisclosureGroup("Checks and revisions") {
                        Text("Mac checks completed "+Date(timeIntervalSince1970:Double(d.checked)/1000).formatted(date:.abbreviated,time:.shortened))
                        if d.qa.isEmpty {Text("This workflow has no separate QA task.").foregroundStyle(.secondary)}
                        ForEach(d.qa.indices,id:\.self){i in Text(verbatim:d.qa[i]).textSelection(.enabled)}
                        Text("Current\n"+d.base+"\n\nProposed\n"+d.head).font(.caption.monospaced()).textSelection(.enabled)
                    }
                }
                files(d)
                if receipt==nil {
                    Section {
                        Button {confirmation=true} label:{
                            Label(sending ? "Sending to Mac…" : "Merge on Mac",systemImage:"arrow.triangle.merge").font(.headline)
                        }.disabled(!enabled)
                    } footer: {
                        Text("Save open Unity scenes first. The Mac checks both branches again and creates one local merge commit. Push separately. You can use Undo merge on the Mac.")
                    }
                }
            } else if problem==nil && current {ProgressView("Checking the reviewed changes…")}
        }
        .navigationTitle("Review merge")
        .navigationBarTitleDisplayMode(.inline)
        .modifier(DesktopMonitor())
        .task(id:offer.digest){await load()}
        .confirmationDialog("Merge into "+(detail?.branch ?? "the project")+" on Mac?",isPresented:$confirmation,titleVisibility:.visible) {
            Button("Merge reviewed changes"){Task{await decide()}}
        } message: {
            if let d=detail {
                Text("Apply \(d.files.count) file changes from \(d.head.prefix(8)) to \(d.branch) at \(d.base.prefix(8)) on \(device?.name ?? "Mac")? This updates the local checkout. It won’t push to GitHub.")
            }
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
                    MacMergeFile(change:file,plan:d,scope:scope)
                } label: {
                    VStack(alignment:.leading,spacing:6){
                        Text(file.name).font(.callout.bold())
                        Text(file.path).font(.caption.monospaced()).foregroundStyle(.secondary)
                        HStack {
                            Text(file.status.capitalized).foregroundStyle(file.status=="deleted" ? Color.red:Color.secondary)
                            Spacer()
                            if file.binary || file.lfsHash != nil {
                                Label(file.lfsHash==nil ? "Binary":"Git LFS",systemImage:"doc.richtext")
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
        problem=nil
        do {
            let link=try await studio.client()
            let data=try await link.object(scope,offer.digest)
            let value=try offer.verified(data)
            try Task.checkCancellation()
            guard current else{throw Issue.stale}
            detail=value;reviewed=data
        } catch {
            if !Task.isCancelled {problem="Can’t verify these changes. Reconnect the same workspace or review them on the Mac."}
        }
    }
    private func decide() async {
        guard enabled,let mac=device,let base=studio.space,let reviewed else{return}
        sending=true
        defer {sending=false}
        do {
            let link=try await studio.client()
            guard current,base.scope==studio.space?.scope else {throw Issue.stale}
            receipt=try await link.runOnDesktop(mac,in:base,id:ticket,decision:.merge,merge:offer,reviewed:reviewed)
            problem=nil
        } catch {problem="Couldn’t confirm the merge. Check Recent requests on this Mac before trying again."}
        await studio.pollDesktops()
    }
}


private struct MacMergeFile:View {
    @EnvironmentObject private var studio:Studio
    let change:MacMerge.Change
    let plan:MacMerge.Detail
    let scope:String
    @State private var result:JobArtifacts?
    @State private var store:ArtifactFiles?
    @State private var notice:String?
    @State private var loading=false
    @State private var search=""
    @State private var showContext=true
    private struct Line:Identifiable {
        let id:Int
        let text:String
        var tint:Color {
            if text.hasPrefix("@@") || text.hasPrefix("diff ") || text.hasPrefix("index ") {return .cyan}
            if text.hasPrefix("+"){return .signal}
            if text.hasPrefix("-"){return .red}
            return .primary
        }
    }
    @State private var rows:[Line]=[]
    var body:some View {
        List {
            Section {
                Text(change.path).font(.caption.monospaced()).textSelection(.enabled)
                LabeledContent(change.status.capitalized,value:ByteCountFormatter.string(fromByteCount:Int64(change.bytes),countStyle:.file))
                DisclosureGroup("Git file IDs"){
                    if let before=change.before {Text("Before\n"+before).font(.caption.monospaced()).textSelection(.enabled)}
                    if let after=change.after {Text("After\n"+after).font(.caption.monospaced()).textSelection(.enabled)}
                }
            }
            if (change.binary || change.lfsHash != nil) && change.after != nil {
                Section {
                    if let result,let store,let item=result.items.first {
                        NavigationLink {
                            ArtifactDetail(item:item,catalog:result,files:store)
                        } label:{Label("Open verified preview",systemImage:"eye")}
                    } else if loading {ProgressView("Checking the integration copy…")}
                    else {Button("Load proposed file"){Task{await preview()}}}
                    if let notice {Text(notice).font(.callout).foregroundStyle(.orange)}
                } footer:{Text("Only the version matching the proposed Git file can open here.")}
            }
            if let patch=change.patch {
                Section {
                    if patch.utf8.count>1100 {
                        TextField("Find in diff",text:$search)
                            .textInputAutocapitalization(.never).autocorrectionDisabled()
                    }
                    Toggle("Show surrounding lines",isOn:$showContext)
                    ForEach(rows){line in
                        Text(verbatim:line.text).font(.system(.caption,design:.monospaced))
                            .foregroundStyle(line.tint)
                            .textSelection(.enabled).lineSpacing(2)
                            .listRowInsets(EdgeInsets(top:3,leading:10,bottom:3,trailing:10))
                            .listRowSeparator(.hidden)
                    }
                    if rows.isEmpty { Text("No matching lines").foregroundStyle(.secondary) }
                } header:{
                    Text("+\(change.insertions) added  −\(change.deletions) removed")
                }
                .task(id:search+(showContext ? "1":"0")) {
                    let query=search
                    let context=showContext
                    let parsed=await Task.detached(priority:.userInitiated){
                        let lines=patch.components(separatedBy:"\n")
                        let start=lines.firstIndex(where:{$0.hasPrefix("@@")}) ?? 0
                        return lines.enumerated().compactMap{offset,text -> Line? in
                            guard offset>=start else{return nil}
                            guard context || text.hasPrefix("+") || text.hasPrefix("-") || text.hasPrefix("@@") else {return nil}
                            guard query.isEmpty || text.localizedCaseInsensitiveContains(query) else{return nil}
                            return Line(id:offset,text:text)
                        }
                    }.value
                    if !Task.isCancelled {rows=parsed}
                }
            } else if change.status=="deleted" {
                Label("This binary file will be removed.",systemImage:"trash").foregroundStyle(.orange)
            } else { Text("This file has no line diff.").foregroundStyle(.secondary) }
        }
        .navigationTitle(change.name)
        .navigationBarTitleDisplayMode(.inline)
        .environment(\.defaultMinListRowHeight,24)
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
            guard let entry=tree.visible.first(where:{$0.path==change.path}),let blob=entry.blob,
                  blob.size<=268435456,(change.lfsHash.map{$0==blob.h} ?? (blob.size==change.bytes)) else{throw Issue.stale}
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
        } catch {notice="No matching copy is available. Let the Mac finish syncing or inspect this file on the Mac."}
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
        studio.devices.first(where:{$0.id==id})?.name ?? "Mac · "+id.prefix(8).uppercased()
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
                        LabeledContent("Studio bundle",value:project.bundleCommitted ? "Committed":"Check on Mac")
                    }
                } footer:{Text("Saved project data from this Mac. Pull to refresh. Live desktop status is in Studio.")}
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
                     description:Text("Open this project on your updated Mac. Reconnect Project sync and allow a minute for the first report."))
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
                    Text(session.stale ? "The branches moved. Refresh on the Mac." : "Resolve the changes in the Mac scene merge window.").font(.caption)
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
        } header:{Text("Mac release checks")} footer:{Text("This is the recorded desktop verdict. Confirm the latest project and player before publishing.")}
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
        } header:{Text("Codex usage on Mac")} footer:{Text("Counts sessions by their last update. Cloud-only sessions and media credits are excluded.")}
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
        } header:{Text("Crash triage")} footer:{Text("Up to five project frames per group. Raw logs stay on your Mac.")}
    }
}
