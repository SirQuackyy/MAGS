import SwiftUI

struct WorkflowBoard: View {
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
            Section("Workflows") {
                if flows.isEmpty && current { Text("No feature plans yet.").foregroundStyle(.secondary) }
                ForEach(flows) { flow in
                    NavigationLink {
                        WorkflowDetail(flow: flow)
                    } label: {
                        VStack(alignment:.leading,spacing:5) {
                            Text(flow.value.blueprint.title)
                            Text(flow.value.stateLabel).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
            }
            ForEach(desktop) { feed in
                if !feed.items.isEmpty {
                    Section("Desktop workflows") {
                        ForEach(feed.items.sorted { $0.failed != $1.failed ? $0.failed : $0.updated > $1.updated }) { run in
                            NavigationLink {
                                List {
                                    Text(run.stateLabel)
                                    if run.tasks.contains(where: { $0.deps != nil }) {
                                        StoredTaskGraph(nodes: run.tasks.map { task in
                                            LiveNode(id: task.id, title: task.title, role: task.role, status: task.status,
                                                     deps: task.deps ?? [], summary: task.summary)
                                        })
                                    }
                                    if run.canRetry {
                                        Button("Retry failed tasks on paired Mac") { desktopRetry=feed.id+"/"+run.id }
                                            .disabled(working || !current)
                                            .confirmationDialog("Queue this retry for the paired desktop?",isPresented:Binding(get:{desktopRetry==feed.id+"/"+run.id},set:{if !$0 {desktopRetry=nil}}),titleVisibility:.visible) {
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
                            } label: {
                                VStack(alignment:.leading) { Text(run.title); Text(run.stateLabel).font(.caption) }
                            }
                        }
                    }
                }
            }
            Section("Backlog") {
                ForEach(backlog.items) { item in
                    VStack(alignment:.leading,spacing:8) {
                        Text(item.prompt)
                        HStack {
                            Text("Priority \(item.priority) · \(item.status)").font(.caption).foregroundStyle(.secondary)
                            Spacer()
                            if item.canRemove {
                                Menu {
                                    if item.status=="queued" {
                                        Button("Plan feature") { Task { await plan(item) } }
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
        .navigationTitle("Workflows and backlog")
        .confirmationDialog("Remove this item from the shared backlog?",isPresented:Binding(get:{removing != nil},set:{if !$0 {removing=nil}}),presenting:removing) { item in
            Button("Remove from backlog",role:.destructive) { Task { await edit(item,retry:false) } }
        } message: { item in Text(item.prompt) }
        .refreshable { await studio.sync(); await load() }
        .task(id:studio.space?.head.digest) { await load() }
    }
    private func load() async {
        guard let base = studio.space else { checkpoint=nil; return }
        do {
            let api = try await studio.client()
            async let list = api.sharedBacklog(in:base)
            async let cards = api.workflows(in:base)
            async let local = api.desktopActivity(in:base)
            let (items,records,activity) = try await (list,cards,local)
            try Task.checkCancellation()
            guard studio.space?.scope == base.scope, studio.space?.head == base.head else { return }
            backlog=items; flows=records; desktop=activity; checkpoint=base.head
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
