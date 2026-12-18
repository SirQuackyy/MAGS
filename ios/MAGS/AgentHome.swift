import SwiftUI

struct AgentHome: View {
    var creating=false
    @EnvironmentObject private var account:AccountCloud
    @EnvironmentObject private var studio: Studio
    @EnvironmentObject private var editor: EditorSession
    @State private var pending: AgentRequest?
    @State private var picking = false
    @State private var originalPrompt: String?
    @State private var response: String?
    @FocusState private var writing: Bool
    private var device: DesktopDevice? { studio.devices.first { $0.id == editor.feed } }
    private var hasMac: Bool { editor.feed != nil }
    private var cloud: [WorkspaceWorkflow] {
        let flows=studio.verifiedReviews?.cloud ?? []
        return flows.filter { $0.value.needsReview } + flows.filter { !$0.value.needsReview }
    }
    private var jobs: [Job] { studio.jobs.filter { $0.target?.tool == "codex" } }
    private var cloudPlan: WorkspaceWorkflow? {
        if let id=editor.lastID {return cloud.first { $0.id==id }}
        if editor.receipt != nil {return nil}
        return cloud.first(where:{$0.value.gate=="awaiting-approval"}) ?? cloud.first
    }
    var body: some View {
        Group {
        if creating { newWork } else {
        VStack(spacing:0) {
            EditorStrip(labels:["Chat","Blueprint","Activity","Changes"],index:$editor.agentPage)
            switch editor.agentPage {
            case 1: blueprints
            case 2: RunsHome()
            case 3: changes
            default: chat
            }
            if editor.agentPage == 0 { composer }
        }
        }
        }
        .background(Color.ink)
        .interactiveDismissDisabled(editor.sending)
        .sheet(isPresented:$picking) { ContextPicker() }
        .sheet(item:$pending) { request in
            AgentConfirmation(request:request,changeTarget:{ mac in
                editor.feed=mac?.feed
                if mac != nil {editor.planning=true}
                prepare()
            }) {
                pending=nil
                editor.sending=true
                Task { await send(request) }
            }
        }
        .onAppear { focusIfNeeded() }
        .task(id:cloudPlan?.id) {
            originalPrompt=nil
            guard let id=cloudPlan?.id,editor.lastPrompt==nil,let base=studio.space,
                  let job=studio.snapshot.jobs[id],job.projectScope==base.scope,
                  let api=try? await studio.client(),let data=try? await api.object(job.commit,job.input),
                  let source=try? JobTarget.verified(data,for:job),source.scope==base.scope,source.tool=="codex",
                  let object=try? JSONSerialization.jsonObject(with:data) as? [String:Any],
                  let args=object["args"] as? [String:String],let prompt=args["prompt"],!PreviousTask.decision(prompt),
                  !Task.isCancelled,studio.space?.scope==base.scope else {return}
            originalPrompt=prompt.replacingOccurrences(of:#"(?i)^feature\s*:\s*"#,with:"",options:.regularExpression)
        }
        .task(id:editor.lastID.flatMap { studio.snapshot.jobs[$0]?.outputs.last }) {
            response=nil
            guard let id=editor.lastID,let job=studio.snapshot.jobs[id],job.projectScope==studio.space?.scope,
                  let hash=job.outputs.last,let raw=try? await studio.client().object(job.commit,hash),
                  !Task.isCancelled,job.projectScope==studio.space?.scope else {return}
            let catalog=JobArtifacts.inspect(raw,job:job)
            guard catalog.tool=="codex" else {return}
            if let summary=catalog.summary {response=summary}
            else if let row=try? JSONSerialization.jsonObject(with:raw) as? [String:Any],
                    let result=row["result"] as? [String:Any],let content=result["content"] as? [[String:Any]],
                    let text=content.first(where:{$0["type"] as? String=="text"})?["text"] as? String {
                response=String(text.prefix(2000))
            }
        }
        .onChange(of:editor.composing) { _,_ in focusIfNeeded() }
    }
    private func focusIfNeeded() {
        if editor.composing { writing=editor.draft.isEmpty;editor.composing=false }
    }
    private var chat: some View {
        ScrollView {
            LazyVStack(alignment:.leading,spacing:11) {
                HStack(spacing:7) {
                    StudioMark(size:23)
                    Text("Codex").font(.subheadline.bold())
                    Text("· Orchestrator").font(.caption).foregroundStyle(Color.quiet)
                    Spacer()
                    Menu {
                        NavigationLink { WorkerToolLibrary(initial:"codex") } label:{ Label("Codex tool",systemImage:"sparkles") }
                        Button("Connected devices"){ editor.sheet = .desktops }
                        Button("Project reports"){ editor.sheet = .reports }
                        Button("Shared library"){ editor.sheet = .library }
                    } label: { Label("Agents",systemImage:"slider.horizontal.3").font(.footnote).frame(minHeight:40) }
                }
                if let note=studio.note ?? studio.reviewError {
                    Label(note,systemImage:"exclamationmark.triangle").font(.footnote).foregroundStyle(.orange)
                }
                RunningStrip()
                if let prompt=editor.lastPrompt { bubble(prompt) }
                if let ticket=editor.receipt {
                    let mac=studio.devices.first { $0.feed==editor.receiptFeed }
                    let status=mac?.confirmed(ticket) ?? ticket
                    Button {editor.sheet = .desktops} label: {
                        Label(status.message,systemImage:"desktopcomputer").font(.callout).multilineTextAlignment(.leading)
                    }
                }
                if let id=editor.lastID {
                    if let job=studio.snapshot.jobs[id] {
                        NavigationLink { Detail(id:id) } label: { JobLine(job:job) }.buttonStyle(.plain)
                    } else if studio.snapshot.outbox.contains(where:{$0.command.job==id}) {
                        Button("Waiting for delivery · Open sync") { editor.sheet = .accounts }
                    } else { Button("Request sent · Open jobs") {editor.sheet = .jobs} }
                }
                if let response,cloudPlan==nil {Text(response).textSelection(.enabled).lineLimit(12)}
                if let flow=cloudPlan {
                    if let originalPrompt, editor.lastPrompt==nil {
                        bubble(originalPrompt)
                    }
                    Text(flow.value.blueprint.summary).lineLimit(5).fixedSize(horizontal:false,vertical:true)
                    PlanCard(flow:flow)
                } else if studio.space == nil {
                    ProgressView("Loading workspace…")
                } else if editor.lastPrompt==nil && studio.verifiedReviews?.desktop.flatMap(\.items).contains(where:{$0.gate=="awaiting-approval"}) != true {
                    Text("What should we work on?").font(.title2.bold())
                    Text("Describe a feature for a blueprint, or choose Task to send a direct instruction to the cloud worker.").foregroundStyle(Color.quiet)
                    HStack {
                        Button { editor.planning=true;writing=true } label:{Label("Plan a feature",systemImage:"square.stack.3d.up")}.buttonStyle(EditorButton(primary:true))
                        Button { picking=true } label:{Label("Add context",systemImage:"paperclip")}.buttonStyle(EditorButton())
                    }
                }
                desktopPlans
                HStack {
                    Button { editor.sheet = .desktops } label: {
                        let online=studio.devices.filter(\.connected)
                        Label(studio.deviceError ? "Status unavailable" : studio.deviceCheck==nil ? "Checking desktop…" : online.isEmpty ? (account.onlineRunners.isEmpty ? "No desktop online" : "Check local copy") : online.count==1 ? online[0].name+" connected" : "\(online.count) desktops online",systemImage:"desktopcomputer")
                            .foregroundStyle(online.isEmpty ? Color.quiet : .signal)
                    }
                    Spacer()
                    Button { editor.sheet = .backlog } label:{ HStack { Text("Backlog"); Image(systemName:"chevron.right") } }
                }.font(.footnote).frame(minHeight:40)
                if !jobs.isEmpty {
                    HStack {
                        Text("Recent requests").font(.headline)
                        Spacer()
                        Button("All jobs") { editor.sheet = .jobs }.font(.footnote)
                    }
                    ForEach(jobs.filter{$0.id != editor.lastID}.prefix(6)) { job in
                        NavigationLink {Detail(id:job.id)} label:{ JobLine(job:job) }.buttonStyle(.plain)
                        Divider()
                    }
                }
            }.padding(.horizontal,15).padding(.vertical,10)
        }.scrollDismissesKeyboard(.interactively)
        .refreshable { await studio.sync(); await studio.pollDesktops(); await studio.refreshReviewIndex() }
    }
    private func bubble(_ text:String) -> some View {
        HStack {
            Spacer(minLength:30)
            Text(text).font(.callout).padding(12).textSelection(.enabled)
                .background(Color.edge,in:UnevenRoundedRectangle(topLeadingRadius:15,bottomLeadingRadius:15,bottomTrailingRadius:4,topTrailingRadius:15))
        }
    }
    @ViewBuilder private var desktopPlans: some View {
        if let base=studio.space {
            ForEach(studio.verifiedReviews?.desktop ?? []) { feed in
                ForEach(feed.items.filter{$0.gate=="awaiting-approval"}) { run in
                    NavigationLink {
                        List {
                            if let plan=run.plan { DesktopReview(run:run,plan:plan,feed:feed.feed,scope:base.scope) }
                            else { Label("Open this blueprint on the desktop to review it.",systemImage:"desktopcomputer") }
                        }.navigationTitle(run.displayTitle).navigationBarTitleDisplayMode(.inline)
                    } label: {
                        VStack(alignment:.leading,spacing:10) {
                            StageLabel(title:studio.desktopName(feed.feed)+" · "+run.stateLabel,tone:.orange)
                            Text(run.displayTitle).font(.headline)
                            if let plan=run.plan { Text(plan.card.summary).lineLimit(3).foregroundStyle(Color.quiet) }
                            Label(run.plan == nil ? "Review on desktop" : "Review blueprint",systemImage:"square.stack.3d.up").foregroundStyle(Color.linkBlue)
                        }.frame(maxWidth:.infinity,alignment:.leading).padding(14).background(Color.panel,in:RoundedRectangle(cornerRadius:10))
                    }.buttonStyle(.plain)
                }
            }
        }
    }
    private var blueprints: some View {
        ScrollView {
            LazyVStack(alignment:.leading,spacing:12) {
                desktopPlans
                ForEach(cloud) { flow in PlanCard(flow:flow) }
                if cloud.isEmpty && studio.verifiedReviews?.desktop.flatMap(\.items).contains(where:{$0.gate=="awaiting-approval"}) != true {
                    ContentUnavailableView("No blueprints yet",systemImage:"square.stack.3d.up",description:Text("Plan a feature in Chat to get started."))
                    Button("Plan a feature") {editor.compose(plan:true)}.buttonStyle(EditorButton(primary:true))
                }
            }.padding(15)
        }.refreshable {await studio.sync();await studio.refreshReviewIndex()}
    }
    private var changes: some View {
        List {
            if let base=studio.space {
                NavigationLink {RepositoryPanel(scope:base.scope,initialView:"compare")} label:{Label("Compare branches",systemImage:"arrow.triangle.branch")}
            }
            ForEach(cloud.filter{!($0.value.execution?.changes ?? []).isEmpty}) { item in
                NavigationLink {WorkflowDetail(flow:item)} label:{
                    VStack(alignment:.leading) {
                        Text(item.value.blueprint.title).font(.headline)
                        Text("\(item.value.execution?.changes?.count ?? 0) changes · "+item.value.stateLabel).font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
            Button {editor.tab = .review} label:{Label("Review decisions",systemImage:"checkmark.square")}
        }.scrollContentBackground(.hidden)
    }
    private func startOption(_ plan:Bool,_ title:String,_ explanation:String)->some View {
        Button {
            editor.planning=plan
            if !plan {editor.feed=nil}
        } label:{
            HStack(spacing:14) {
                Image(systemName:editor.planning==plan ? "checkmark.circle.fill":"circle")
                    .font(.title2).foregroundStyle(editor.planning==plan ? Color.linkBlue:.quiet)
                VStack(alignment:.leading,spacing:4) {
                    Text(title).font(.headline)
                    Text(explanation).font(.subheadline).foregroundStyle(Color.quiet)
                }.frame(maxWidth:.infinity,alignment:.leading)
            }.multilineTextAlignment(.leading).frame(minHeight:58).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityAddTraits(editor.planning==plan ? .isSelected:[])
    }
    private var newWork:some View {
        ScrollView {
            VStack(alignment:.leading,spacing:15) {
                Text("What should change?").font(.largeTitle.bold())
                TextField("Describe the change you want",text:$editor.draft,axis:.vertical)
                    .lineLimit(5...12).frame(minHeight:116,alignment:.topLeading).focused($writing)
                    .font(.title3).padding(13)
                    .overlay(RoundedRectangle(cornerRadius:12).stroke(Color.edge,lineWidth:1.3))
                    .accessibilityIdentifier("work.brief")
                if let entry=editor.attachment {
                    HStack {
                        Image(systemName:"doc")
                        Text((entry.path as NSString).lastPathComponent).fontWeight(.semibold)
                        Spacer()
                        Button {editor.attachment=nil} label:{Image(systemName:"xmark.circle.fill").frame(width:44,height:44)}
                            .foregroundStyle(Color.quiet).accessibilityLabel("Remove "+entry.path)
                    }.padding(.leading,12).overlay(RoundedRectangle(cornerRadius:10).stroke(Color.edge))
                }
                Button {writing=false;picking=true} label:{
                    Label(editor.attachment==nil ? "Add context":"Change context",systemImage:"paperclip").frame(minHeight:44)
                }
                Text("How to start").font(.title2.bold())
                startOption(true,"Draft a plan","Review steps before work begins.")
                startOption(false,"Run a cloud task","Can change files immediately.")
                Divider()
                HStack {Label("Run on",systemImage:hasMac ? "desktopcomputer":"icloud").font(.headline);Spacer();targetPicker}
                if hasMac && device?.ready != true {
                    Text("This Mac is busy or offline. Reconnect or choose Cloud.").foregroundStyle(Color.caution)
                }
                if let issue=editor.deliveryError {
                    Text(issue).foregroundStyle(Color.caution)
                    if hasMac {Button("Check connections"){editor.sheet = .desktops}}
                }
            }.padding(20).disabled(editor.sending)
        }.scrollDismissesKeyboard(.interactively)
            .navigationTitle("New work").navigationBarTitleDisplayMode(.inline)
            .safeAreaInset(edge:.bottom) {
                Button(action:prepare) {
                    HStack {Text(editor.sending ? "Sending…":"Review request");Spacer();Image(systemName:"arrow.right")}
                }.buttonStyle(EditorButton(primary:true)).accessibilityIdentifier("work.review")
                    .disabled(editor.sending || studio.space==nil || editor.draft.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty || (hasMac && device?.ready != true))
                    .padding(.horizontal,20).padding(.vertical,10).background(Color.chrome)
            }
    }
    private var composer: some View {
        VStack(alignment:.leading,spacing:6) {
            if let error=editor.deliveryError {Text(error).foregroundStyle(.orange).font(.caption)}
            HStack(spacing:8) {
                if let entry=editor.attachment {
                    Button { editor.attachment=nil } label: {
                        HStack(spacing:4) { Image(systemName:"paperclip");Text((entry.path as NSString).lastPathComponent).lineLimit(1);Image(systemName:"xmark.circle.fill") }
                    }.accessibilityLabel("Remove \(entry.path)")
                } else if let base=studio.space {
                    Label("r\(base.head.revision)",systemImage:"point.3.connected.trianglepath.dotted").foregroundStyle(Color.quiet)
                }
                Spacer(minLength:1)
                Menu {
                    Button("Feature blueprint"){editor.planning=true}
                    Button("Direct cloud task"){editor.planning=false; editor.feed=nil}
                } label:{ Text(editor.planning || hasMac ? "Plan":"Task").fontWeight(.semibold).frame(minHeight:36) }
                targetPicker
            }.font(.caption)
            HStack(alignment:.bottom,spacing:7) {
                Button {picking=true} label:{ Image(systemName:"plus").frame(width:40,height:44) }.accessibilityLabel("Attach a project file")
                TextField("Ask Codex…",text:$editor.draft,axis:.vertical).lineLimit(1...5)
                    .font(.body).focused($writing).frame(minHeight:44)
                Button {prepare()} label: {
                    if editor.sending {ProgressView().frame(width:44,height:44)}
                    else { Image(systemName:"arrow.up").font(.headline).foregroundStyle(Color.actionText).frame(width:36,height:36)
                        .background(Color.blueAction,in:RoundedRectangle(cornerRadius:8)).frame(width:44,height:44) }
                }.accessibilityLabel("Review request")
                    .disabled(studio.space==nil || editor.draft.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty || (hasMac && device?.ready != true))
            }.background(Color.panel,in:RoundedRectangle(cornerRadius:10))
            .overlay(RoundedRectangle(cornerRadius:10).stroke(Color.edge))
            if hasMac && device?.ready != true {
                Text("This desktop is busy or offline. Reconnect or choose Cloud.").font(.caption).foregroundStyle(.orange)
            }
        }.disabled(editor.sending).padding(.horizontal,13).padding(.bottom,10)
        .background(Color.chrome).overlay(alignment:.top){Divider()}
    }
    private var targetPicker: some View {
        Menu {
            Button { editor.feed=nil } label: { Label("Cloud worker",systemImage:"icloud") }
            ForEach(studio.devices.filter(\.online)) { mac in
                Button {editor.feed=mac.feed;editor.planning=true} label: {
                    Label(mac.name+(mac.ready ? "" : !mac.sourceValid ? " · Unavailable" : mac.connected ? " · Busy":" · Offline"),systemImage:"desktopcomputer")
                }.disabled(!mac.ready)
            }
            ForEach(AccountRunner.pending(account.onlineRunners,devices:studio.devices,project:studio.profile?.projectID ?? "")) {machine in
                Button {editor.sheet = .desktops} label:{
                    Label(machine.name+(machine.status(for:studio.profile?.projectID ?? "")=="No local copy" ? " · No local copy":" · Waiting for controls"),systemImage:"desktopcomputer")
                }
            }
            Button("Manage devices") {editor.sheet = .desktops}
        } label: {
            HStack(spacing:5) {
                Image(systemName:hasMac ? "desktopcomputer":"icloud")
                Text(hasMac ? device?.name ?? "Desktop":"Cloud").lineLimit(1).truncationMode(.middle)
                Image(systemName:"chevron.down").font(.caption2)
            }.padding(.horizontal,9).padding(.vertical,6).foregroundStyle(.white)
                .background(Color.panel,in:RoundedRectangle(cornerRadius:7)).frame(maxWidth:136,minHeight:38,alignment:.trailing)
        }.accessibilityLabel("Run on \(hasMac ? device?.name ?? "unavailable desktop" : "Cloud")")
    }
    private func prepare() {
        guard !editor.sending,let base=studio.space,let profile=studio.profile else {return}
        guard !hasMac || device?.ready==true else {editor.deliveryError="The selected desktop is unavailable.";return}
        guard !PreviousTask.decision(editor.draft) else {editor.deliveryError="Open Review to decide on a workflow.";return}
        do {
            pending=try AgentRequest(id:editor.macTicket,workspace:base,profile:profile,mac:device,planning:editor.planning,text:editor.draft,context:editor.attachment)
            writing=false
        } catch Issue.oversized {editor.deliveryError="Shorten the request and file reference to 8 KB."}
          catch Issue.stale {editor.deliveryError="The selected file changed. Open it again to confirm the current version."}
          catch {editor.deliveryError="Enter a task or feature description."}
    }
    @MainActor private func send(_ request:AgentRequest) async {
        defer {editor.sending=false}
        do {
            if let mac=request.mac {
                try request.check(studio.space,profile:studio.profile,devices:studio.devices)
                if !mac.supportsPhoneIntake {
                    do {try studio.remember(request,on:mac)}
                    catch Issue.conflict {editor.deliveryError="This request already has a ticket. Check its receipt before sending again.";return}
                    catch {editor.deliveryError="Couldn’t save a local ticket. Nothing was sent.";return}
                }
                let receipt=try await studio.sendDesktopBrief(request.prompt,id:request.id,device:mac,in:request.workspace)
                guard studio.space?.scope==request.workspace.scope,studio.profile==request.profile else {return}
                studio.reconcileRequests(studio.devices,explicit:(mac.feed,receipt))
                editor.receipt=receipt;editor.receiptFeed=mac.feed;editor.lastID=nil
            } else {
                let api=try await studio.client()
                let catalog=try await api.catalog()
                guard catalog.contains(where:{$0.codex}) else {throw Issue.invalid}
                try request.check(studio.space,profile:studio.profile,devices:studio.devices)
                let draft=try request.cloudDraft()
                try await studio.submitTask(draft)
                guard studio.space?.scope==request.workspace.scope,studio.profile==request.profile else {return}
                editor.lastID=draft.command.job;editor.receipt=nil
            }
            editor.lastPrompt=request.prompt.replacingOccurrences(of:#"(?i)^feature\s*:\s*"#,with:"",options:.regularExpression)
            editor.deliveryError=nil;editor.draft="";editor.attachment=nil
            editor.macTicket=UUID()
            if creating && editor.sheet == .newWork { editor.sheet = .requests }
            if request.mac != nil {await studio.pollDesktops()}
        } catch let conflict as ActionConflict {
            guard let mac=request.mac,studio.profile==request.profile else{return}
            editor.deliveryError=studio.conflictMessage(conflict,feed:mac.feed,ticket:request.id)
        } catch Issue.stale {editor.deliveryError="The workspace, file or desktop session changed. Check the latest version before sending."}
          catch Issue.busy {editor.deliveryError="A brief is saved for this desktop. Open its New desktop workflow screen to retry the same brief."}
          catch {editor.deliveryError=request.mac == nil ? error.localizedDescription : "Delivery is unconfirmed. Check desktop requests before retrying the same brief."}
    }
}

private struct AgentConfirmation: View {
    @EnvironmentObject private var account:AccountCloud
    @State private var checking=true
    @State private var issue:String?
    @State private var pendingChanges=false
    @State private var conflict:[RunnerConflict]=[]
    private func check() async {
        #if DEBUG && targetEnvironment(simulator)
        if SimulatorStudy.enabled {checking=false;return}
        #endif
        guard let mac=request.mac else{checking=false;return}
        checking=true
        do {
            try await account.loadRunners()
            guard let owner=account.owner,
                let runner=account.onlineRunners.first(where:{$0.copies.contains(where:{$0.live && $0.project==request.profile.projectID && $0.feed==mac.feed})})
            else {throw Issue.stale}
            var entries=[RunnerConflict]()
            for copy in runner.copies where copy.project != request.profile.projectID && copy.live {
                let (status,runs)=try await account.studioActivity(copy.project,owner,runner.id)
                if status["auto"] as? Bool==true || !runs.isEmpty {
                    entries.append(RunnerConflict(project:copy.project,owner:owner,target:runner.id,auto:status["auto"] as? Bool==true,runs:runs))
                }
            }
            conflict=entries;issue=nil
        }catch{issue="Couldn’t verify this desktop and its other workflows. Refresh before sending."}
        checking=false
    }
    private func pauseFirst() async {
        pendingChanges=true
        defer{pendingChanges=false}
        do {
            for row in conflict {
                if row.auto {try await row.change(account,"pause-auto")}
                for run in row.runs {try await row.change(account,"pause-workflow",run)}
            }
            await check()
        } catch let problem as ActionConflict {
            if conflict.contains(where:{$0.owner==account.owner && $0.project==problem.project && $0.target==problem.desktop}) {
                issue=account.title(problem.project)+" · "+problem.message
            }
        } catch Issue.busy {issue="Pause is queued. Waiting for a desktop receipt. Check again before starting."}
          catch Issue.busy {issue="Pause is queued. Waiting for a desktop receipt. Check again before starting."}
          catch Issue.conflict {issue="A workflow changed on the desktop. Check again before pausing it."}
          catch {issue="Pause wasn’t confirmed for every workflow. Nothing new was sent. Refresh to check which ones paused."}
    }

    let request: AgentRequest
    let changeTarget:(DesktopDevice?)->Void
    let confirm: () -> Void
    @EnvironmentObject var studio: Studio
    @Environment(\.dismiss) var dismiss
    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment:.leading,spacing:16) {
                    let target=request.mac.map{studio.shortDeviceName($0.feed)} ?? "Cloud"
                    Text(request.planning ? "Plan on "+target : "Run a cloud task").font(.largeTitle.bold())
                    Text(studio.projectName+" · Checkpoint \(request.workspace.head.revision)").foregroundStyle(Color.quiet)
                    Text("Your brief").font(.title2.bold()).padding(.top,6)
                    Text(request.summary)
                        .textSelection(.enabled).frame(maxWidth:.infinity,alignment:.leading)
                    if let file=request.context {
                        Divider()
                        NavigationLink {FileDetail(space:request.workspace,entry:file)} label:{
                            HStack {Label((file.path as NSString).lastPathComponent,systemImage:"doc");Spacer();Image(systemName:"chevron.right")}
                                .frame(minHeight:44)
                        }.buttonStyle(.plain)
                    }
                    Divider()
                    Text("Destination").font(.title2.bold())
                    if request.planning {
                        ForEach(studio.devices) { mac in
                            destination(mac,studio.shortDeviceName(mac.feed),mac.ready ? "Ready":mac.online ? "Busy":"Offline")
                        }
                    }
                    destination(nil,"Cloud","")
                    if let selected=request.mac,!studio.devices.contains(where:{$0.feed==selected.feed && $0.session==selected.session && $0.ready}) {
                        Label("The selected Mac is unavailable. Edit the request or choose another destination.",systemImage:"exclamationmark.triangle").foregroundStyle(Color.caution)
                    }
                    if checking {ProgressView("Checking other projects…")}
                    if let issue {Text(issue).foregroundStyle(.orange);Button("Check again"){Task{await check()}}}
                    if !conflict.isEmpty {
                        VStack(alignment:.leading,spacing:8) {
                            Label("Other projects are active",systemImage:"exclamationmark.triangle").font(.headline)
                            ForEach(conflict) {group in
                                Text(account.title(group.project)+(group.auto ? " · Auto mode":"")).font(.subheadline.bold())
                                ForEach(group.runs.indices,id:\.self){n in Text(group.runs[n]["title"] as? String ?? "Running task").font(.callout)}
                            }
                            Text("Running together shares this desktop’s resources. You can pause the listed work before starting.").font(.callout)
                            Button(pendingChanges ? "Waiting for this desktop…" : "Pause other work first"){Task{await pauseFirst()}}
                                .disabled(pendingChanges || checking || issue != nil)
                        }.padding().background(Color.orange.opacity(0.1),in:RoundedRectangle(cornerRadius:12))
                    }
                    Divider()
                    Text("Before you send").font(.title2.bold())
                    Text(request.planning ? "Planning can use credits. You’ll review the plan before implementation starts." : "A direct task can edit the shared project and use provider credits immediately.").foregroundStyle(request.planning ? Color.primary : .caution)
                }.padding()
            }.background(Color.ink).navigationTitle("Review request").navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement:.cancellationAction) {Button("Edit"){dismiss()}.disabled(pendingChanges)} }
            .safeAreaInset(edge:.bottom) {
                Button(!conflict.isEmpty ? "Run both projects" : request.planning ? "Send for planning":"Queue cloud task",action:confirm).disabled(checking || pendingChanges || issue != nil || !validTarget)
                    .buttonStyle(EditorButton(primary:true)).padding().background(Color.chrome)
            }
        }.task {await check()}.presentationDetents([.large]).interactiveDismissDisabled(pendingChanges)
    }
    private var validTarget:Bool {
        (try? request.check(studio.space,profile:studio.profile,devices:studio.devices)) != nil
    }
    private func destination(_ mac:DesktopDevice?,_ name:String,_ status:String)->some View {
        let selected=mac?.feed==request.mac?.feed
        return Button {if !selected {changeTarget(mac)}} label:{
            HStack(spacing:12) {
                Image(systemName:selected ? "checkmark.circle.fill":"circle").foregroundStyle(selected ? Color.signal:.quiet)
                Label(name,systemImage:mac==nil ? "icloud":"desktopcomputer").font(.headline)
                Spacer()
                Text(status).foregroundStyle(mac?.ready==true ? Color.signal:.quiet)
            }.frame(minHeight:44).contentShape(Rectangle())
        }.buttonStyle(.plain).disabled(pendingChanges || checking || mac?.ready==false)
            .accessibilityAddTraits(selected ? .isSelected:[])
    }
}

private struct ContextPicker: View {
    @EnvironmentObject var s: Studio
    @EnvironmentObject var editor: EditorSession
    @Environment(\.dismiss) var dismiss
    @State private var query=""
    var body: some View {
        NavigationStack {
            List {
                ForEach((s.space?.visible ?? []).filter {query.isEmpty || $0.path.localizedCaseInsensitiveContains(query)}) { entry in
                    Button { editor.attachment=entry;dismiss() } label: {
                        Label(entry.path,systemImage:ProjectThumbnail.symbol(entry.path)).font(.subheadline)
                    }
                }
            }.searchable(text:$query,prompt:"Find a file in this workspace")
                .navigationTitle("Attach project file").navigationBarTitleDisplayMode(.inline)
                .toolbar { Button("Cancel") {dismiss()} }
        }
    }
}

struct JobLine: View {
    let job: Job
    var body: some View {
        HStack(spacing:12) {
            Image(systemName:job.needsAttention ? "exclamationmark.triangle" : job.target?.tool=="codex" ? "sparkles":"icloud")
                .foregroundStyle(job.needsAttention ? Color.orange : Color.linkBlue)
            VStack(alignment:.leading,spacing:3) {
                Text(job.title).font(.subheadline.bold()).lineLimit(2)
                if let date=job.submitted { Text(date,style:.relative).font(.caption).foregroundStyle(Color.quiet) }
            }
            Spacer()
            StageLabel(title:job.statusLabel,tone:job.needsAttention ? .orange : job.state=="done" ? .signal:.linkBlue)
        }.frame(minHeight:44).contentShape(Rectangle())
    }
}

private struct PlanCard: View {
    let flow: WorkspaceWorkflow
    @EnvironmentObject var studio: Studio
    var body: some View {
        VStack(alignment:.leading,spacing:0) {
            if let base=studio.space,let entry=flow.cover(in:base) { ProjectThumbnail(entry:entry,base:base).frame(height:140).overlay(alignment:.bottomLeading){CoverCaption(entry:entry)} }
            VStack(alignment:.leading,spacing:11) {
                ViewThatFits(in:.horizontal) {
                    HStack {
                        Text(flow.value.blueprint.title).font(.headline).fixedSize()
                        Spacer()
                        StageLabel(title:flow.value.stateLabel,tone:flow.value.needsReview ? .orange:.signal).fixedSize()
                    }
                    VStack(alignment:.leading,spacing:4) {
                        Text(flow.value.blueprint.title).font(.headline)
                        StageLabel(title:flow.value.stateLabel,tone:flow.value.needsReview ? .orange:.signal)
                    }
                }
                let tasks=flow.value.blueprint.tasks
                if !tasks.isEmpty {
                    Text(tasks.count==1 ? "1 task" : "\(tasks.count) tasks · \(tasks.filter{$0.deps.isEmpty}.count) ready to start").font(.footnote).foregroundStyle(Color.quiet)
                }
                NavigationLink {WorkflowDetail(flow:flow)} label: {
                    Label(flow.value.gate=="awaiting-approval" ? "Review blueprint" : flow.value.needsReview ? "Review changes" : "View run",systemImage:"square.stack.3d.up")
                }.buttonStyle(EditorButton(primary:true))
            }.padding(13)
        }.background(Color.panel).clipShape(RoundedRectangle(cornerRadius:11))
        .overlay(RoundedRectangle(cornerRadius:11).stroke(Color.edge))
    }
}

private struct RunnerConflict:Identifiable {
    let project,owner,target:String
    let auto:Bool
    let runs:[[String:Any]]
    var id:String {project}
    @MainActor func change(_ account:AccountCloud,_ op:String,_ run:[String:Any]?=nil) async throws {
        try await account.studioChange(project,owner,target,op,run)
    }
}
struct AutomationHold:View {
    let machine,project,owner:String
    @EnvironmentObject private var account:AccountCloud
    @State private var paused=false
    @State private var progress=false
    @State private var message:String?
    var body:some View {
        Group {
            if paused {
                Button("Resume auto mode"){Task{
                    progress=true
                    defer{progress=false}
                    do{
                        try await RunnerConflict(project:project,owner:owner,target:machine,auto:false,runs:[]).change(account,"resume-auto")
                        paused=false;message=nil;try? await account.loadRunners()
                    } catch let problem as ActionConflict {
                        if account.owner==owner,problem.project==project,problem.desktop==machine {message=problem.message}
                    } catch {message="Couldn’t resume auto mode. Refresh connections."}
                }}.disabled(progress)
            }
            if let message {Text(message).font(.caption)}
        }.task(id:machine+project){
            let v=try? await account.projectRequest(project,owner,"studio",["op":"inspect","target":machine])
            paused=v?["autoCapable"] as? Bool==true && v?["auto"] as? Bool==false && v?["online"] as? Bool==true
        }
    }
}
