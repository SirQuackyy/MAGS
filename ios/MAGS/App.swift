import SwiftUI
import UniformTypeIdentifiers
import Network

#if !(DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE)
@main struct Companion:App {
    @UIApplicationDelegateAdaptor(PhoneAlerts.self) var alerts
    @StateObject private var account=AccountCloud()
    @AppStorage(PhoneView.appearance) private var appearance = PhoneAppearance.studio
    @State private var inspecting=Set<UUID>()
    @ViewBuilder private var entry:some View {
        if let studio=account.workspace,account.owner != nil {
            ActiveWorkspace(studio:studio).id(ObjectIdentifier(studio))
        } else { Welcome() }
    }
    var body:some Scene {
        WindowGroup {
            Group {
                #if DEBUG && targetEnvironment(simulator)
                if SimulatorStudy.enabled { SimulatorWorkspace() }
                else if ProcessInfo.processInfo.arguments.contains("--verify-offline") {
                    NavigationStack { LevelLab() }.environmentObject(Studio())
                } else {
                    entry
                }
                #else
                entry
                #endif
            }
            .environmentObject(account).environmentObject(alerts)
            .environment(\.focusInspector,{id,visible in
                if visible {inspecting.insert(id)}else{inspecting.remove(id)}
            })
            .preferredColorScheme(appearance.style(inspecting:!inspecting.isEmpty)).tint(.linkBlue)
            .background(Color.ink.ignoresSafeArea())
        }
    }
}

private struct ActiveWorkspace:View {
    @EnvironmentObject var account:AccountCloud
    @ObservedObject var studio:Studio
    @EnvironmentObject var alerts:PhoneAlerts
    @Environment(\.scenePhase) var phase
    var body:some View {
        WorkspaceTabs()
            .environmentObject(studio)
            .task(id:"\(phase == .active)-\(studio.space?.scope ?? "")-\(alerts.revision)"){
                guard phase == .active,studio.paired else{return}
                await alerts.refresh(studio)
            }
            .task(id:phase) {
                guard phase == .active else{return}
                repeat {
                    try? await account.loadRunners()
                    do {try await Task.sleep(for:.seconds(20))} catch{return}
                } while !Task.isCancelled
            }
            .task(id:phase) {
                guard phase == .active else{return}
                let monitor=NWPathMonitor()
                let paths=AsyncStream<NWPath.Status>(bufferingPolicy:.bufferingNewest(2)) { stream in
                    monitor.pathUpdateHandler={stream.yield($0.status)}
                    monitor.start(queue:DispatchQueue(label:"studio.mags.connection"))
                }
                defer {monitor.cancel()}
                var lost=false
                for await status in paths {
                    guard !Task.isCancelled else{return}
                    if status != .satisfied {lost=true;continue}
                    guard lost else{continue}
                    lost=false
                    // Refresh read-only views without replaying control requests.
                    async let updates:Void=studio.networkRestored()
                    try? await account.refreshRunnerPresence()
                    await updates
                }
            }
            .onAppear { studio.monitor(phase == .active) }
            .onDisappear { studio.monitor(false);studio.suspendDesktops() }
            .onChange(of:phase){ _,value in studio.monitor(value == .active) }
    }
}

#endif

struct WorkspaceTabs:View {
    @EnvironmentObject var alerts:PhoneAlerts
    @EnvironmentObject private var studio:Studio
    @Environment(\.scenePhase) private var phase
    @StateObject private var editor = EditorSession()
    @AppStorage(PhoneView.appearance) private var appearance=PhoneAppearance.studio
    @State private var newCount=0
    @State private var alertID=UUID()
    @State private var previous:Int?
    private var summary:ReviewSummary {studio.reviewSummary}
    private var watchingWorkflows:Bool {
        editor.tab == .workflows || editor.tab == .review ||
            (alerts.destination.map{alerts.accepts($0,in:studio)} ?? false)
    }
    var body:some View {
        VStack(spacing:0) {
            TabView(selection:$editor.tab) {
                NavigationStack { VStack(spacing:0) {EditorHeader();ProjectInbox()}.toolbar(.hidden,for:.navigationBar) }
                    .toolbar(.hidden,for:.tabBar).tag(EditorTab.review)
                NavigationStack { VStack(spacing:0) {EditorHeader();RunsHome()}.toolbar(.hidden,for:.navigationBar) }
                    .toolbar(.hidden,for:.tabBar).id(editor.runsReset).tag(EditorTab.workflows)
                NavigationStack { VStack(spacing:0) {EditorHeader();ToolShelf()}.toolbar(.hidden,for:.navigationBar) }
                    .toolbar(.hidden,for:.tabBar).tag(EditorTab.tools)
                Files().toolbar(.hidden,for:.tabBar).tag(EditorTab.files)
            }
            EditorTabs()
        }
        .background(Color.chrome.ignoresSafeArea())
        .sheet(item:$editor.sheet) { route in EditorDestination(route:route).preferredColorScheme(appearance.style(inspecting:false)) }
        .sheet(item:$alerts.destination) { route in AlertLanding(route:route) }
        .safeAreaInset(edge:.top,spacing:0) {
            if newCount>0 && summary.phone>0 && editor.tab != .review && phase == .active {
                HStack(spacing:14) {
                    Button {
                        editor.tab = .review;newCount=0
                    } label: {
                        Label(summary.phone==1 ? "1 decision ready to review" : "\(summary.phone) decisions ready to review",systemImage:"checkmark.seal.fill")
                            .font(.callout.weight(.semibold)).frame(maxWidth:.infinity,alignment:.leading)
                    }
                    Button { newCount=0 } label: { Image(systemName:"xmark").frame(width:44,height:44) }
                        .accessibilityLabel("Dismiss review notice")
                }.padding(.leading,16).padding(.trailing,4).background(Color.panel)
            }
        }
        #if DEBUG && targetEnvironment(simulator)
        .onAppear {
            if SimulatorStudy.enabled {
                editor.tab = EditorTab(rawValue:ProcessInfo.processInfo.environment["MAGS_CHECK_TAB"] ?? "") ?? .review
                editor.feed=SimulatorStudy.mac
                editor.attachment=SimulatorStudy.doc
                editor.draft=SimulatorStudy.brief
            }
        }
        #endif
        .task(id:alertID) {
            guard newCount>0 else{return}
            do { try await Task.sleep(for:.seconds(7));newCount=0 } catch {}
        }
        .onChange(of:editor.tab) { _,tab in if tab == .review { newCount=0 } }
        .onChange(of:"\(summary.phone)/\(studio.verifiedReviews != nil)/\(studio.deviceCheck != nil)",initial:true) { _,_ in
            let count=summary.phone
            guard studio.verifiedReviews != nil,studio.deviceCheck != nil else {previous=nil;return}
            defer {previous=count}
            if count==0 {newCount=0}
            guard phase == .active,let previous,count>previous,editor.tab != .review,
                  !alerts.enabled || alerts.registered==nil else{return}
            newCount=count;alertID=UUID()
        }
        .onChange(of:phase) { _,phase in
            if phase != .active { newCount=0;previous=nil;studio.suspendDesktops() }
        }
        .task(id:phase == .active ? studio.foregroundEpoch : nil) {
            guard phase == .active,studio.space != nil else { return }
            await studio.monitorDesktops()
        }
        .task(id:"\(phase == .active)-\(studio.foregroundEpoch)-\(watchingWorkflows)") {
            guard phase == .active else {return}
            await studio.monitorWorkflows(focused:watchingWorkflows)
        }
        .onChange(of:alerts.foregroundHint?.id) { _,_ in
            guard phase == .active,let hint=alerts.foregroundHint,alerts.accepts(hint,in:studio) else{return}
            let epoch=studio.foregroundEpoch
            Task {
                guard phase == .active,studio.foregroundEpoch==epoch,alerts.accepts(hint,in:studio) else{return}
                await studio.receivedActivity(scope:hint.scope,kind:hint.kind)
            }
        }
        .task(id:phase == .active ? studio.space?.head.digest : nil) {
            guard phase == .active else { return }
            await studio.refreshReviewIndex()
        }
        .environmentObject(editor)
        .environment(\.defaultMinListRowHeight,44)
        .listSectionSpacing(14)
        .font(.body)
        .navigationBarTitleDisplayMode(.inline)
    }
}

struct Blueprint:View {
    var body:some View {
        Canvas { context,size in
            let dx=size.width/16
            let dy=size.height/10
            for x in 0...16 {
                for y in 0...10 {
                    context.fill(Path(ellipseIn:CGRect(x:CGFloat(x)*dx,y:CGFloat(y)*dy,width:1.8,height:1.8)),with:.color(.signal.opacity(0.3)))
                }
            }
            let rooms=[CGRect(x:1,y:4,width:3,height:4),CGRect(x:6,y:1,width:4,height:3),
                       CGRect(x:6,y:6,width:4,height:3),CGRect(x:12,y:2,width:3,height:5)]
            var links=Path()
            links.move(to:CGPoint(x:2*dx,y:6*dy))
            for pt in [(5,6),(5,2),(8,2),(8,8),(11,8),(11,5),(14,5)] {
                links.addLine(to:CGPoint(x:CGFloat(pt.0)*dx,y:CGFloat(pt.1)*dy))
            }
            context.stroke(links,with:.color(.signal.opacity(0.55)),style:StrokeStyle(lineWidth:2,dash:[4,3]))
            for (i,r) in rooms.enumerated(){
                let box=r.applying(.init(scaleX:dx,y:dy))
                let shape=Path(roundedRect:box,cornerRadius:6)
                context.fill(shape,with:.color(.panel))
                context.stroke(shape,with:.color(i==3 ? .orange : .signal),lineWidth:1.5)
                let icon=Image(systemName:["flag.fill","cube","square.stack.3d.up","sparkles"][i])
                context.draw(Text(icon).foregroundColor(i==3 ? .orange : .signal),at:CGPoint(x:box.midX,y:box.midY))
            }
        }.accessibilityHidden(true)
    }
}
struct Welcome:View {
    @EnvironmentObject var account:AccountCloud
    @EnvironmentObject var alerts:PhoneAlerts
    @Environment(\.dismiss) private var dismiss
    var body:some View {
        NavigationStack {
            ScrollView {
                VStack(alignment:.leading,spacing:20) {
                    HStack { StudioMark(size:34); Text("MAGS Companion").font(.headline.bold()) }
                    AccountLanding(account:account,open:{ id in
                        if account.workspace?.profile?.projectID==id {dismiss()}
                        else {Task {await account.openProject(id,alerts:alerts)}}
                    })
                }.padding(20)
            }.background(Color.ink.ignoresSafeArea()).toolbar(.hidden,for:.navigationBar)
        }
    }
}
struct WorkspaceSwitcherButton:View {
    @State private var showing=false
    var body:some View {
        Button { showing=true } label: {
            Label("Switch workspace",systemImage:"folder.badge.gearshape")
        }
        .buttonStyle(.borderless)
        .sheet(isPresented:$showing) { WorkspaceSwitcher() }
    }
}

struct WorkspaceSwitcher:View {
    @Environment(\.dismiss) var dismiss
    var body:some View {
        Welcome().safeAreaInset(edge:.top,alignment:.trailing){
            Button("Done"){dismiss()}.padding(.horizontal).frame(minHeight:44)
        }
    }
}

struct Board:View {
    @EnvironmentObject var s:Studio
    @State private var creating=false
    @State private var filter=0
    @State private var allWorkspaces=false
    @State private var jobSearch=""
    private var jobs:[Job] {
        let items=allWorkspaces ? s.serviceJobs : s.jobs
        return items.filter { job in
            guard job.matchesSearch(jobSearch) || (!jobSearch.isEmpty && s.jobWorkspace(job).localizedCaseInsensitiveContains(jobSearch)) else {return false}
            switch filter {
            case 1:return job.state=="review" || job.recovery?.pending==true
            case 2:return ["queued","running"].contains(job.state)
            case 3:return job.state=="done" || job.recovery?.pending==false
            case 4:return job.needsAttention
            default:return true
            }
        }
    }
    @ViewBuilder private var jobFilters:some View {
        HStack {
            Image(systemName:"magnifyingglass").foregroundStyle(.secondary)
            TextField("Find tool, role or job ID",text:$jobSearch)
                .autocorrectionDisabled().textInputAutocapitalization(.never)
            if !jobSearch.isEmpty {
                Button { jobSearch="" } label: { Image(systemName:"xmark.circle.fill") }
                    .buttonStyle(.plain).accessibilityLabel("Clear job search")
            }
        }
        Picker("Show jobs from",selection:$allWorkspaces) {
            Text(s.workspaceName).tag(false)
            Text("All workspaces").tag(true)
        }
        if s.identifyingJobs {
            ProgressView("Checking older job records…")
        } else if !s.unidentifiedJobs.isEmpty {
            VStack(alignment:.leading,spacing:5) {
                Text("\(s.unidentifiedJobs.count) older tasks still need workspace labels. All workspaces includes them.")
                    .font(.caption).foregroundStyle(.secondary)
                Button(s.identificationError ? "Retry older records" : "Check more records") {
                    Task { await s.identifyJobs(s.unidentifiedJobs) }
                }.buttonStyle(.borderless)
            }
        }
    }
    var body:some View {
        List {
                HStack {
                    NavigationLink { RunsHome() } label: { Label("Runs",systemImage:"point.3.connected.trianglepath.dotted") }
                    Spacer()
                    Button { creating=true } label: { Label("Preview",systemImage:"plus") }.buttonStyle(.borderless)
                }
                if let failure=s.reviewError { Label(failure,systemImage:"exclamationmark.triangle").font(.caption).foregroundStyle(.orange) }
                if let note=s.note { Label(note,systemImage:"exclamationmark.triangle").font(.callout).foregroundStyle(.orange) }
                if !allWorkspaces && (filter==0 || filter==2) && jobSearch.isEmpty { RunningStrip() }
                Section("Cloud jobs & artifacts") {
                    jobFilters
                    Picker("Filter",selection:$filter) {
                        Text("All").tag(0); Text("Review").tag(1); Text("Active").tag(2); Text("Done").tag(3); Text("Issues").tag(4)
                    }.pickerStyle(.segmented)
                    ForEach(jobs){ job in
                        NavigationLink { Detail(id:job.id) } label:{
                            HStack(spacing:14){
                                Image(systemName:job.recovery != nil ? "arrow.triangle.branch" : job.needsAttention ? "exclamationmark.triangle" : job.plan.first=="project.run" ? "cloud" : job.plan.first=="mesh.block" ? "cube" : "map")
                                    .font(.title3).foregroundStyle(Color.signal).frame(width:40,height:40)
                                    .background(Color.signal.opacity(0.1),in:RoundedRectangle(cornerRadius:11))
                                VStack(alignment:.leading,spacing:5){
                                    ServiceJobTitle(job:job).font(.headline)
                                    if let target=job.target {
                                        Text(target.discipline+" · r"+String(target.revision)).font(.caption).foregroundStyle(.secondary)
                                    }
                                    if allWorkspaces || job.plan != ["project.run"] {
                                        Text(s.jobWorkspace(job)).font(.caption).foregroundStyle(.secondary)
                                    }
                                    HStack {
                                        Text(String(job.id.suffix(8))).font(.caption.monospaced())
                                        if let date=job.submitted { Text(date,style:.relative).font(.caption) }
                                    }.foregroundStyle(.secondary)
                                }
                                Spacer()
                                Text(job.statusLabel).font(.caption.bold()).foregroundStyle(job.needsAttention ? Color.orange : (job.state=="review" || job.recovery?.pending==true ? Color.signal : Color.secondary))
                            }.padding(.vertical,4)
                        }
                    }
                    if jobs.isEmpty { ContentUnavailableView("No matching cloud jobs",systemImage:"tray",description:Text("New jobs appear here after the service confirms them.")) }
                }
            }
            .task(id:s.space?.scope) {
                allWorkspaces=false;jobSearch="";filter=0
                await s.identifyJobs(s.unidentifiedJobs)
            }
            .navigationTitle("Jobs & artifacts").navigationBarTitleDisplayMode(.inline).refreshable { await s.sync(); await s.pollDesktops(); await s.refreshReviewIndex() }
            .scrollContentBackground(.hidden).background(Color.ink)
            .sheet(isPresented:$creating){ Composer() }
    }
}
struct Composer:View {
    @EnvironmentObject var s:Studio
    @Environment(\.dismiss) var dismiss
    @State private var mesh=false
    @State private var kind=PreviewKind.bsp
    @State private var pending:Draft?
    @State private var confirming=false
    @State private var dress=true
    @State private var seed="42"
    @State private var width=48
    @State private var height=32
    @State private var x=1.0
    @State private var y=2.0
    @State private var z=0.5
    @State private var sending=false
    @State private var errorText:String?
    private var summary:String {
        let target=s.profile?.projectID ?? ""
        let dimensions=mesh ? "Block mesh · \(x) × \(y) × \(z)" :
            "\(kind.title) · \(width) × \(height) · Seed \(seed)" + (dress ? " · Furniture" : "")
        return "Project \(target)\n\(dimensions)\nThis may use project compute. The request stays queued until delivered."
    }
    var body:some View {
        NavigationStack {
            Form {
                if s.profile?.mesh==true {
                    Picker("Template",selection:$mesh){ Text("Level").tag(false);Text("Block mesh").tag(true) }.pickerStyle(.segmented)
                }
                if mesh {
                    Stepper("Width \(x, specifier:"%.1f")",value:$x,in:0.1...100,step:0.1)
                    Stepper("Depth \(y, specifier:"%.1f")",value:$y,in:0.1...100,step:0.1)
                    Stepper("Height \(z, specifier:"%.1f")",value:$z,in:0.1...100,step:0.1)
                } else {
                    Section("Layout"){
                        Picker("Generator",selection:$kind) {
                            ForEach(s.profile?.hostedKinds ?? [.bsp],id:\.rawValue){ choice in
                                Text(choice.title).tag(choice)
                            }
                        }
                        .onChange(of:kind){ _,choice in
                            width=min(width,choice.limit)
                            height=min(height,choice.limit)
                        }
                        if s.profile?.extraLayouts != true {
                            Text("Your cloud profile currently enables BSP layouts.").font(.footnote).foregroundStyle(.secondary)
                        }
                        Stepper("Width \(width)",value:$width,in:24...kind.limit)
                        Stepper("Height \(height)",value:$height,in:24...kind.limit)
                        HStack { Text("Seed"); TextField("Seed",text:$seed).multilineTextAlignment(.trailing).keyboardType(.numberPad)
                            Button { seed=String(Int.random(in:0...2147483647)) } label:{ Image(systemName:"dice") }.buttonStyle(.borderless) }
                        Toggle("Add furniture",isOn:$dress)
                    }
                }
                Section("Cloud execution"){
                    Text("This queues one hosted job for review. It can use your project’s compute budget. Queued jobs retry automatically when connected.")
                    Button("Review preview request") {
                        guard !sending,let p=s.profile else { return }
                        do {
                            pending=try mesh ? Draft.block(commit:p.commit,width:x,depth:y,height:z) :
                                Draft.preview(commit:p.commit,width:width,height:height,seed:Int(seed) ?? -1,dress:dress,kind:kind)
                            errorText=nil
                            confirming=true
                        } catch { errorText="Enter a whole number from 0 to 2147483647." }
                    }.disabled(sending)
                    .confirmationDialog("Queue one hosted preview?",isPresented:$confirming,titleVisibility:.visible,presenting:pending) { draft in
                        Button("Queue preview") {
                            guard !sending else { return }
                            sending=true
                            Task { await s.queue(draft);dismiss() }
                        }
                        Button("Cancel",role:.cancel) {}
                    } message: { _ in
                        Text(summary)
                    }
                    if let errorText { Text(errorText).foregroundStyle(.orange) }
                }
            }.navigationTitle("New preview").toolbar { Button("Close"){dismiss()} }
        }
    }
}
struct Account:View {
    @EnvironmentObject private var account:AccountCloud
    @EnvironmentObject var alerts:PhoneAlerts
    @State private var testCode=""
    @State private var removing=false
    @State private var discard:Draft?
    @EnvironmentObject var s:Studio
    var body:some View {
        List {
                Section {
                    NavigationLink {
                        ScrollView { AccountLanding(account:account,settingsOnly:true).padding() }
                            .navigationTitle("Account")
                    } label: { Label("Account, models and keys",systemImage:"person.crop.circle") }
                    NavigationLink { SyncedSettings() } label: { Label("Desktop & cloud settings",systemImage:"gearshape") }
                    NavigationLink { NotificationPreferences() } label: {
                        LabeledContent {Text(alerts.enabled ? "On":"Off")} label: {Label("Notifications",systemImage:"bell.badge")}
                    }
                }
                Section("Connection"){
                    LabeledContent("Workspace",value:s.projectName)
                    WorkspaceSwitcherButton()
                    JobRecoveryLink()
                    NavigationLink { List { DesktopControlSection(reviewsOnly:false) }.navigationTitle("Devices") } label:{ DesktopStatusLine() }
                    if let base=s.space {
                        NavigationLink { RepositoryPanel(scope:base.scope) } label:{Label("Repository and branches",systemImage:"arrow.triangle.branch")}
                    }
                    Text(s.profile?.api ?? "").font(.caption.monospaced()).textSelection(.enabled)
                    LabeledContent("Service project",value:s.profile?.projectID ?? "")
                    LabeledContent("Last event",value:String(s.snapshot.cursor))
                    if let last=s.last { LabeledContent("Last sync"){ Text(last,style:.time) } }
                    if let space=s.space { LabeledContent("Checkpoint",value:String(space.head.revision)) }
                    Button("Test connection"){ Task { await s.verify() } }.disabled(s.syncing || s.busy)
                    if let status=s.connectionCheck { Text(status).font(.footnote) }
                    Text("Checks for workflow changes more often while you watch. Reconnects on return and slows checks after errors.").font(.footnote).foregroundStyle(.secondary)
                    if let sample=s.foregroundTiming {
                        DisclosureGroup("Board sync timing") {
                            LabeledContent("Recent revisions",value:String(sample.count))
                            LabeledContent("95th percentile",value:"\(sample.p95) ms")
                            LabeledContent("99th percentile",value:"\(sample.p99) ms")
                            Text("Time from the previous check until the board receives a new revision, including the wait between checks. Covers the last 256 revisions in All or Active, even when filters hide the changed workflow.").font(.footnote).foregroundStyle(.secondary)
                        }
                    }
                    Button("Sync now"){ Task { await s.sync() } }.disabled(s.syncing)
                    if let note=s.note { Text(note).foregroundStyle(.orange) }
                }
                Section("Test both directions") {
                    Text("Choose Test iPhone on desktop and enter its 16 characters. This exchanges two replies in a separate test workspace.").font(.footnote)
                    TextField("Desktop test code",text:$testCode).textInputAutocapitalization(.never).autocorrectionDisabled()
                    Button("Verify with desktop"){ Task { await s.phoneCheck(testCode.lowercased()) } }
                        .disabled(!testCode.lowercased().matches("[a-f0-9]{16}") || s.busy || s.syncing)
                    if let message=s.phoneResult { Text(message).font(.footnote) }
                }
                Section("Waiting on this device"){
                    if !s.notes.isEmpty {
                        LabeledContent("Notes waiting to sync",value:String(s.notes.filter { $0.queued }.count))
                        Text("Review local drafts and conflicts in Files.").font(.footnote).foregroundStyle(.secondary)
                    }
                    if s.snapshot.outbox.isEmpty { Text("No pending commands").foregroundStyle(.secondary) }
                    ForEach(s.snapshot.outbox){ d in
                        LabeledContent(d.command.type.capitalized,value:String(d.command.job.suffix(8)))
                        let parked=s.snapshot.decisionIsParked(d.id)
                        if parked || s.conflictID==d.id || s.profile?.permits(d)==false {
                            Text(parked ? "Decision out of date. Other jobs can still sync. Discard this request to review the latest result." :
                                 s.conflictID==d.id ? "Delivery paused. Review the current job or workspace before removing this request." :
                                 "Paused. This profile does not enable this preview.")
                                .font(.footnote).foregroundStyle(.orange)
                            Button("Discard request",role:.destructive){ discard=d }.disabled(s.syncing)
                        }
                    }
                }
                .confirmationDialog("Remove this request from the device?",isPresented:Binding(get:{ discard != nil },set:{ if !$0 {discard=nil} }),titleVisibility:.visible,presenting:discard) { item in
                    Button("Remove from queue",role:.destructive){ Task { await s.discardRequest(item) } }
                } message: { _ in
                    Text("This leaves jobs already received by the service in place.")
                }
                Section("Offline results") {
                    Text("Save up to eight verified outputs from a job. Copies stay on this device for this account and service project after sign-out.").font(.footnote)
                    Button("Remove offline copies",role:.destructive){ removing=true }
                        .confirmationDialog("Remove all saved outputs for this project from this device?",isPresented:$removing) {
                            Button("Remove copies",role:.destructive){ s.clearSaved() }
                        }
                }
                Button("Sign out",role:.destructive){
                    Task { await account.leave(alerts) }
                }.disabled(s.syncing || s.busy || account.busy)
            }.navigationTitle("Workspace & sync").navigationBarTitleDisplayMode(.inline)
    }
}

struct CloudTools:View {
    @EnvironmentObject var s:Studio
    @State private var tool=CloudAsset.sprite
    @State private var value=120
    @State private var result:Data?
    @State private var status:String?
    @State private var running=false
    @State private var preview=false
    var body:some View {
        Form {
                Section("Quick generators") {
                    Button("Level, dressing or enabled block mesh") { preview=true }
                    Picker("Asset",selection:$tool) {
                        ForEach(CloudAsset.allCases,id:\.rawValue){ Text($0.label).tag($0) }
                    }.onChange(of:tool) { _,_ in result=nil;status=nil }
                    Stepper("\(tool == .sprite ? "Hue" : "Degrees per second") · \(value)",value:$value,in:1...360)
                        .onChange(of:value){ _,_ in result=nil;status=nil }
                    Button("Generate in cloud") { Task { await generate() } }
                    if let result {
                        Payload(data:result)
                        Text((try? tool.path(result)) ?? "").font(.caption.monospaced())
                        Button("Save to shared project") { Task { await save(result) } }
                    }
                }
                if running { ProgressView() }
                if let status { Text(status).font(.callout).textSelection(.enabled) }
            }.disabled(running || s.busy || s.space==nil)
            .navigationTitle("Quick generators").sheet(isPresented:$preview){ Composer() }
    }
    private func generate() async {
        guard !running else { return }
        running=true;result=nil;status=nil
        defer { running=false }
        do {
            let api=try await s.client()
            result=try await api.generate(tool,value:value)
        } catch Issue.server(404) { status="This service needs the cloud generator update." }
          catch { status=error.localizedDescription }
    }
    private func save(_ data:Data) async {
        guard !running,let base=s.space else { return }
        running=true;status=nil
        defer { running=false }
        do {
            let updated=try await s.write(in:base) { api in try await api.addAsset(tool,data:data,in:base) }
            status="Saved to checkpoint \(updated.head.revision)."
        } catch { status=error.localizedDescription }
    }
}

private struct ModelPreference:View {
    @ObservedObject var account:AccountCloud
    let owner:String
    let mode:String
    let title:String
    @State private var draft=""
    @State private var editingRevision:Int?
    var body:some View {
        if let choice=account.models[mode] {
            VStack(alignment:.leading,spacing:8) {
                HStack {
                    Text(title).font(.subheadline.bold())
                    Spacer()
                    Menu("Choose") {
                        ForEach((mode=="local" ? ["default"] : []) + ["gpt-5.4-mini","gpt-5.4","gpt-6-luna"],id:\.self) { name in
                            Button(name=="default" ? "Codex default" : name) {
                                if editingRevision==nil {editingRevision=choice.revision}
                                draft=name
                            }
                        }
                    }
                }
                HStack {
                    TextField("Model ID",text:Binding(get:{editingRevision==nil ? choice.id : draft},set:{value in
                        if editingRevision==nil {editingRevision=choice.revision}
                        draft=value
                    })).textFieldStyle(.roundedBorder).autocorrectionDisabled().textInputAutocapitalization(.never)
                    Button("Save"){
                        guard let revision=editingRevision else{return}
                        let model=draft.trimmingCharacters(in:.whitespacesAndNewlines)
                        Task{await account.perform{
                            try await account.setModel(mode,model,revision,owner)
                            editingRevision=nil;draft=""
                        }}
                    }.disabled(editingRevision==nil || choice.revision != editingRevision || draft.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
                }
                if let revision=editingRevision {
                    if revision != choice.revision {Text("Another device saved "+choice.id+".").font(.footnote)}
                    Button("Use saved model"){editingRevision=nil;draft=""}.font(.footnote)
                }
            }
        }
    }
}

private struct AccountLanding:View {
    @EnvironmentObject var alerts:PhoneAlerts
    @ObservedObject var account:AccountCloud
    var settingsOnly=false
    var open:((String)->Void)?
    @State private var name=""
    @State private var provider="openai"
    @State private var secret=""
    @State private var baseRevision:Int?
    var body:some View {
        VStack(alignment:.leading,spacing:18) {
            if account.owner == nil {
                NativeAccountForm(account:account)
            } else {
                if !settingsOnly {
                HStack {Text("Your studio").font(.title.bold());Spacer()
                    Button("Refresh"){Task{await account.perform{try await account.refresh()}}}
                }
                Text("Projects").font(.headline)
                if account.projects.isEmpty { Text("Create a private project to get started.").foregroundStyle(.secondary) }
                ForEach(account.projects, id: \.self){ p in
                    if let id=p["projectId"],let owner=account.owner {
                        if p["status"]=="READY" {
                            Button {open?(id)} label: {
                                HStack {
                                    Image(systemName:"folder.fill").foregroundStyle(Color.linkBlue)
                                    VStack(alignment:.leading,spacing:4) {
                                        Text(p["name"] ?? "Project").font(.headline)
                                        Text("Private · "+String(id.prefix(8))).font(.caption).foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                    Image(systemName:"chevron.right").foregroundStyle(.secondary)
                                }.padding().background(Color.panel,in:RoundedRectangle(cornerRadius:14))
                            }.buttonStyle(.plain)
                        } else {
                            Button("Finish setup · "+(p["name"] ?? "Project")) {
                                Task {await account.perform{
                                    _ = try await account.projectRequest(id,owner,"repository",[:])
                                    try await account.refresh()
                                }}
                            }
                        }
                    }
                }
                if let login=account.github {
                Label("Private repositories belong to @\(login) on GitHub.",systemImage:"lock.fill").font(.footnote)
                TextField("New project name",text:$name).textFieldStyle(.roundedBorder)
                Button("Create private project"){Task{await account.perform{try await account.create(name);name=""}}}.disabled(name.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
                } else {
                    Text("Connect your personal GitHub account in the MAGS portal, then refresh here. Your private repositories will stay under your GitHub account.").foregroundStyle(.secondary)
                    Link("Sign in to GitHub",destination:URL(string:AccountCloud.profile.api+"/login")!)
                        .buttonStyle(.borderedProminent)
                }
                Divider()
                }
                if settingsOnly {
                    Text("Account").font(.title2.bold())
                    preferences
                }else {
                    DisclosureGroup("Account, models and keys"){preferences.padding(.top,12)}
                }
            }
            if account.busy {ProgressView()}
            if let text=account.notice {Text(text).foregroundStyle(.orange).font(.footnote)}
            if account.owner == nil && account.hasSession && !account.busy {
                Button("Use another account") { Task {await account.leave(alerts)} }
            }
        }.disabled(account.busy).controlSize(.large)
        .onChange(of:account.owner){_,_ in secret="";baseRevision=nil;name=""}
        .task {
            await account.perform{try await account.refresh(register:account.workspace == nil)}
            while !Task.isCancelled {
                do {try await Task.sleep(for:.seconds(30))} catch{return}
                if account.owner != nil && secret.isEmpty && UIApplication.shared.applicationState == .active {
                    await account.perform{try await account.refresh()}
                }
            }
        }
    }
    private var preferences:some View {
        VStack(alignment:.leading,spacing:16) {
                if let owner=account.owner {
                    Text("Models for new jobs").font(.headline)
                    Text("Choose a suggestion or enter an available model ID. Changes sync to your other devices.").font(.footnote).foregroundStyle(.secondary)
                    ModelPreference(account:account,owner:owner,mode:"api",title:"OpenAI API · cloud").id(owner+"-api")
                    ModelPreference(account:account,owner:owner,mode:"local",title:"Codex · local").id(owner+"-local")
                    Divider()
                }
                Text("Connected devices").font(.headline)
                ForEach(Array(account.devices.enumerated()),id:\.offset) {_,name in
                    Label(name,systemImage:name.lowercased().contains("phone") ? "iphone":"desktopcomputer").foregroundStyle(.secondary)
                }
                Divider()
                Text("Provider keys").font(.headline)
                Picker("Provider",selection:$provider){
                    Text("OpenAI").tag("openai");Text("Tripo").tag("tripo")
                    Text("ElevenLabs").tag("elevenlabs")
                }.onChange(of:provider){_,_ in secret="";baseRevision=nil}
                SecureField("New API key",text:$secret).textFieldStyle(.roundedBorder).autocorrectionDisabled().textInputAutocapitalization(.never)
                    .onChange(of:secret){_,value in
                        if value.isEmpty {baseRevision=nil}
                        else if baseRevision==nil {baseRevision=account.revisions[provider]}
                    }
                HStack {
                    Button("Save key"){Task{await account.perform{
                        guard let rev=baseRevision else{throw Issue.conflict}
                        try await account.save(provider,secret,rev);secret=""
                    }}}.disabled(secret.count<8)
                    if account.connected.contains(provider) {
                        Button("Remove key",role:.destructive){Task{await account.perform{
                            try await account.save(provider,nil,account.revisions[provider] ?? -1);secret=""
                        }}}
                    }
                }
                Button("Sign out"){secret="";name="";baseRevision=nil;Task{await account.leave(alerts)}}
        }
    }
}

private struct NativeAccountForm:View {
    @ObservedObject var account:AccountCloud
    @State private var email=""
    @State private var password=""
    @State private var code=""
    @Environment(\.scenePhase) private var phase
    private func send(_ resend:Bool=false){
        let pw=password,otp=code
        password="";code=""
        Task {await account.authenticate(email:email,password:pw,code:otp,resend:resend)}
    }
    var body:some View{
        let step=account.step
        let newPassword=step == .signUp || step == .reset
        VStack(alignment:.leading,spacing:14) {
            if step == .signIn {Blueprint().frame(height:144)}
            Text(step.rawValue).font(.largeTitle.bold())
            if step == .signIn || step == .signUp || step == .forgot {
                TextField("Email",text:$email).keyboardType(.emailAddress).textContentType(.emailAddress)
                    .textInputAutocapitalization(.never).autocorrectionDisabled().textFieldStyle(.roundedBorder)
            }
            if step == .signIn || newPassword {
                SecureField(newPassword ? "New password":"Password",text:$password)
                    .textContentType(newPassword ? .newPassword:.password).textFieldStyle(.roundedBorder)
            }
            if newPassword {Text("Use 12 or more characters with upper and lowercase letters, a number and a symbol.").font(.footnote).foregroundStyle(.secondary)}
            if let key=account.setupKey {
                Text("Add this setup key in your authenticator, then enter the six-digit code.")
                Text(key).textSelection(.enabled).font(.system(.footnote,design:.monospaced)).privacySensitive()
                    .opacity(phase == .active ? 1:0)
            }
            if step == .mfa || step == .verify || step == .reset {
                SecureField(step == .mfa ? "Authenticator code":"Email code",text:$code).textContentType(.oneTimeCode).keyboardType(.numberPad).textFieldStyle(.roundedBorder)
            }
            Button{send()}label:{Text(step.rawValue).frame(maxWidth:.infinity)}.buttonStyle(EditorButton(primary:true))
            if step == .signIn {
                Button("Create account"){account.change(.signUp)}.buttonStyle(EditorButton())
                Button("Forgot password?"){account.change(.forgot)}
            }else{
                if step == .verify{Button("Resend code"){send(true)}}
                Button("Back to sign in"){account.change(.signIn)}
            }
        }.onChange(of:step){_,_ in password="";code=""}
    }
}
