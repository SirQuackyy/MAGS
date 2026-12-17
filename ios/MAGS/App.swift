import SwiftUI
import UniformTypeIdentifiers

@main struct Companion:App {
    @UIApplicationDelegateAdaptor(PhoneAlerts.self) var alerts
    @StateObject var studio=Studio()
    init() {
        let panel = UIColor(Color.panel)
        let background = UIColor(Color.ink)
        let nav = UINavigationBarAppearance()
        nav.configureWithOpaqueBackground()
        nav.backgroundColor = background
        nav.titleTextAttributes = [.foregroundColor:UIColor.white]
        nav.largeTitleTextAttributes = [.foregroundColor:UIColor.white]
        UINavigationBar.appearance().standardAppearance = nav
        UINavigationBar.appearance().scrollEdgeAppearance = nav
        UICollectionView.appearance().backgroundColor = background
        UITableView.appearance().backgroundColor = background
        UITableViewCell.appearance().backgroundColor = panel
    }
    @Environment(\.scenePhase) var phase
    var body:some Scene {
        WindowGroup {
            Group {
                NavigationStack { Welcome() }
            }
            .environmentObject(studio).environmentObject(alerts)
            .preferredColorScheme(.dark).tint(.linkBlue)
            .background(Color.ink.ignoresSafeArea())

        }
    }
}

private struct WorkspaceTabs:View {
    @EnvironmentObject var alerts:PhoneAlerts
    @EnvironmentObject private var studio:Studio
    @Environment(\.scenePhase) private var phase
    @StateObject private var editor = EditorSession()
    @State private var newCount=0
    @State private var alertID=UUID()
    @State private var previous:Int?
    private var summary:ReviewSummary {studio.reviewSummary}
    var body:some View {
        VStack(spacing:0) {
            EditorHeader()
            TabView(selection:$editor.tab) {
                NavigationStack { AgentHome() }.id(editor.agentRoot)
                    .toolbar(.hidden,for:.tabBar).tag(EditorTab.agent)
                NavigationStack { WorkflowBoard() }
                    .toolbar(.hidden,for:.tabBar).tag(EditorTab.workflows)
                NavigationStack { ReviewCenter() }
                    .toolbar(.hidden,for:.tabBar).tag(EditorTab.review)
                NavigationStack { ToolShelf() }
                    .toolbar(.hidden,for:.tabBar).tag(EditorTab.tools)
                Files().toolbar(.hidden,for:.tabBar).tag(EditorTab.files)
            }
            EditorTabs()
        }
        .background(Color.chrome.ignoresSafeArea())
        .sheet(item:$editor.sheet) { route in EditorDestination(route:route) }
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
        .task(id:phase == .active ? studio.space?.scope : nil) {
            guard phase == .active else { return }
            await studio.monitorDesktops()
        }
        .task(id:phase == .active ? studio.space?.scope : nil) {
            guard phase == .active else {return}
            await studio.monitorWorkflows()
        }
        .task(id:phase == .active ? studio.space?.head.digest : nil) {
            guard phase == .active else { return }
            await studio.refreshReviewIndex()
        }
        .environmentObject(editor)
        .environment(\.defaultMinListRowHeight,44)
        .listSectionSpacing(14)
        .font(.subheadline)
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
    @EnvironmentObject var s:Studio
    @StateObject private var account=AccountCloud()
    var body:some View {
        ScrollView {
            VStack(alignment:.leading,spacing:22) {
                HStack { StudioMark(size:34); Text("MAGS Companion").font(.headline.bold()) }
                AccountLanding(account:account)
            }.padding(22)
        }.background(Color.ink.ignoresSafeArea())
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
    @EnvironmentObject var studio:Studio
    @Environment(\.dismiss) var dismiss
    @State private var input=""
    @State private var opening=false
    @State private var confirmCreate=false
    @State private var message:String?
    private var name:String { input.trimmingCharacters(in:.whitespacesAndNewlines) }
    private var transferring:Bool { opening || studio.busy || studio.syncing }
    private var valid:Bool { name != studio.workspaceName && (try? Workspace.scope(for:name)) != nil }
    var body:some View {
        NavigationStack {
            Form {
                Section("Current workspace") {
                    Label(studio.workspaceName,systemImage:"checkmark.circle.fill").foregroundStyle(Color.signal)
                    NavigationLink { List { DesktopControlSection(reviewsOnly:false) }.navigationTitle("Devices") } label:{ DesktopStatusLine() }
                    NavigationLink { Account() } label: { Label("Service and sync",systemImage:"icloud") }
                }
                Section {
                    TextField("Workspace name",text:$input)
                        .textInputAutocapitalization(.never).autocorrectionDisabled()
                        .onChange(of:input) { _,_ in message=nil }
                    Button("Open workspace") { open(name) }.disabled(!valid || transferring)
                } footer: {
                    Text("Enter the exact name used on desktop. Names are case-sensitive and use 3–80 letters, numbers, hyphens or underscores.")
                }
                if !studio.recentWorkspaces.isEmpty {
                    Section("Recently opened on this iPhone") {
                        ForEach(studio.recentWorkspaces,id:\.self) { recent in
                            Button(recent) { open(recent) }.disabled(transferring)
                        }
                    }
                }
                Button("Create new workspace") { confirmCreate=true }.disabled(!valid || transferring)
                    .confirmationDialog("Create \(name) on this service?",isPresented:$confirmCreate,titleVisibility:.visible) {
                        Button("Create workspace") { open(name,create:true) }
                    }
                if opening { ProgressView("Checking workspace…") }
                if let message { Text(message).foregroundStyle(.orange) }
            }
            .disabled(opening)
            .navigationTitle("Workspaces").navigationBarTitleDisplayMode(.inline)
            .toolbar { Button("Close") { dismiss() }.disabled(opening) }
        }.interactiveDismissDisabled(opening)
    }
    private func open(_ destination:String,create:Bool=false) {
        guard !opening else { return }
        opening=true
        message=nil
        Task {
            defer { opening=false }
            do {
                try await studio.switchWorkspace(to:destination,create:create)
                dismiss()
            } catch Issue.noCheckpoint {
                message="Couldn’t find a checkpoint for “\(destination)”. Check the spelling or create a workspace."
            } catch Issue.conflict where create {
                message="“\(destination)” already exists or changed during creation. Try Open workspace."
            } catch { message=error.localizedDescription }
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
                    NavigationLink { LiveWorkflows() } label: { Label("Live output",systemImage:"waveform") }
                    Spacer()
                    Button { creating=true } label: { Label("Preview",systemImage:"plus") }.buttonStyle(.borderless)
                }
                if let failure=s.reviewError { Label(failure,systemImage:"exclamationmark.triangle").font(.caption).foregroundStyle(.orange) }
                if let note=s.note { Label(note,systemImage:"exclamationmark.triangle").font(.callout).foregroundStyle(.orange) }
                NavigationLink {
                    WorkflowBoard()
                } label: {
                    Label("Workflows and backlog",systemImage:"list.bullet.rectangle")
                }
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
    @EnvironmentObject var alerts:PhoneAlerts
    @State private var testCode=""
    @State private var removing=false
    @State private var discard:Draft?
    @EnvironmentObject var s:Studio
    var body:some View {
        List {
                Section {
                    NavigationLink { SyncedSettings() } label: { Label("Desktop & cloud settings",systemImage:"gearshape") }
                    NavigationLink { NotificationPreferences() } label: {
                        LabeledContent {Text(alerts.enabled ? "On":"Off")} label: {Label("Notifications",systemImage:"bell.badge")}
                    }
                }
                Section("Connection"){
                    LabeledContent("Workspace",value:s.workspaceName)
                    WorkspaceSwitcherButton()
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
                    Text("Checks every four seconds while open. Reconnects on return and backs off on errors. Sign out to change the service profile.").font(.footnote).foregroundStyle(.secondary)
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
                        if s.conflictID==d.id || s.profile?.permits(d)==false {
                            Text(s.conflictID==d.id ? "The job changed on another device." : "Paused. This profile does not enable this preview.")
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
                    s.monitor(false)
                    Task {
                        if alerts.enabled {await alerts.turnOff(s)}
                        alerts.destination=nil
                        s.signOut()
                        if s.paired {s.monitor(true)}
                    }
                }.disabled(s.syncing || s.busy)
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
    @ObservedObject var account:AccountCloud
    @State private var name=""
    @State private var provider="openai"
    @State private var secret=""
    @State private var baseRevision:Int?
    var body:some View {
        VStack(alignment:.leading,spacing:18) {
            if account.owner == nil {
                NativeAccountForm(account:account)
            } else {
                HStack {Text("Your studio").font(.title.bold());Spacer()
                    Button("Refresh"){Task{await account.perform{try await account.refresh()}}}
                }
                Text("Projects").font(.headline)
                if account.projects.isEmpty { Text("Create a private project to get started.").foregroundStyle(.secondary) }
                ForEach(account.projects, id: \.self){ p in
                    if let id=p["projectId"],let owner=account.owner {
                        if p["status"]=="READY" {
                            NavigationLink {
                                AccountWorkspace(account:account,owner:owner,project:id,name:p["name"] ?? "Project").id(owner+id)
                            } label: {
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
                if let owner=account.owner {
                    Text("Models for new jobs").font(.headline)
                    Text("Choose a suggestion or enter an available model ID. Changes sync to your other devices.").font(.footnote).foregroundStyle(.secondary)
                    ModelPreference(account:account,owner:owner,mode:"api",title:"OpenAI API · cloud").id(owner+"-api")
                    ModelPreference(account:account,owner:owner,mode:"local",title:"Codex · local").id(owner+"-local")
                    Divider()
                }
                Text("Connected devices").font(.headline)
                Text(account.devices.joined(separator:" · ")).foregroundStyle(.secondary)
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
                Button("Sign out"){secret="";name="";baseRevision=nil;Task{await account.logout()}}
            }
            if account.busy {ProgressView()}
            if let text=account.notice {Text(text).foregroundStyle(.orange).font(.footnote)}
        }.disabled(account.busy).controlSize(.large)
        .task {
            await account.perform{try await account.refresh(register:true)}
            while !Task.isCancelled {
                do {try await Task.sleep(for:.seconds(30))} catch{return}
                if account.owner != nil && secret.isEmpty && UIApplication.shared.applicationState == .active {
                    await account.perform{try await account.refresh()}
                }
            }
        }
    }
}

private struct AccountWorkspace: View {
    @ObservedObject var account:AccountCloud
    let owner:String
    let project:String
    let name:String
    @Environment(\.dismiss) private var dismiss
    @State private var live=[String:Any]()
    @State private var jobs=[[String:Any]]()
    @State private var history=[[String:Any]]()
    @State private var section=0
    @State private var prompt=""
    @State private var kind="codex"
    @State private var confirm=false
    @State private var pending:(String,String)?
    @State private var output=""
    @State private var lastUpdate:Date?
    @State private var pendingControl:[String:Any]?
    var body:some View {
        ScrollView {
            VStack(alignment:.leading,spacing:16){
                Picker("View",selection:$section){
                    Text("Workflows").tag(0)
                    Text("Jobs").tag(1)
                    Text("Files").tag(3)
                    Text("History").tag(2)
                }.pickerStyle(.segmented)
                if let text=account.notice{Label(text,systemImage:"exclamationmark.triangle").foregroundStyle(.orange)}
                if let date=lastUpdate{Text("Last checked "+date.formatted(date:.omitted,time:.standard)).font(.caption).foregroundStyle(.secondary)}
                if section==0 {workflows}
                else if section==1 {jobList}
                else if section==3 {AccountFiles(account:account,owner:owner,project:project)}
                else {
                    Text("Imported Studio runs").font(.headline)
                    if history.isEmpty{Text("No previous runs.")}
                    ForEach(history.indices,id:\.self){i in
                        let row=history[i]
                        VStack(alignment:.leading){Text(row["title"] as? String ?? "Run"); Text(row["state"] as? String ?? "").foregroundStyle(.secondary).font(.caption)}
                        Divider()
                    }
                }
            }.padding(18).frame(maxWidth:.infinity,alignment:.leading)
        }.background(Color.ink.ignoresSafeArea())
        .navigationTitle(name).navigationBarTitleDisplayMode(.inline)
        .toolbar{Button{Task{await refresh()}} label:{Image(systemName:"arrow.clockwise")}.disabled(account.busy)}
        .task {
            while !Task.isCancelled {
                if UIApplication.shared.applicationState == .active && section != 3 {await refresh()}
                do{ try await Task.sleep(for:.seconds(15)) }catch{return}
            }
        }
        .onChange(of:account.owner){_,id in if id != owner {dismiss()} }
    }
    private func refresh() async {
        await account.perform{
            do {
                let current=try await account.projectRequest(project,owner,"studio")
                guard current["projectId"] as? String==project else{throw Issue.account}
                live=current
                jobs=try await account.projectRequest(project,owner,"jobs")["jobs"] as? [[String:Any]] ?? []
                if lastUpdate==nil {history=try await account.projectRequest(project,owner,"history")["runs"] as? [[String:Any]] ?? []}
                lastUpdate=Date()
            }
        }
    }
    @ViewBuilder private var workflows:some View{
        let online=live["online"] as? Bool == true
        let runs=live["runs"] as? [[String:Any]] ?? []
        let waiting=(live["request"] as? [String:Any])?["state"] as? String
        Label(online ? "Desktop connected":"Desktop offline",systemImage:online ? "desktopcomputer":"icloud.slash").font(.headline)
        if let state=waiting {Text("Latest request · "+state).foregroundStyle(.secondary).font(.caption)}
        if runs.isEmpty {Text("Connect this project under Projects on your Mac to see its workflows.").foregroundStyle(.secondary)}
        ForEach(runs.indices,id:\.self){i in
            let row=runs[i]
            let paused=row["paused"] as? Bool == true
            VStack(alignment:.leading,spacing:9){
                Text(row["title"] as? String ?? "Workflow").font(.headline)
                Text("\(row["done"] as? Int ?? 0) of \(row["total"] as? Int ?? 0) complete · "+(paused ? "Paused":"\(row["running"] as? Int ?? 0) running")).font(.subheadline).foregroundStyle(.secondary)
                if row["controllable"] as? Bool==true,let idea=row["idea"] as? String,let stamp=row["stamp"] as? String,let revision=live["revision"] as? Int {
                    Button(paused ? "Resume workflow":"Pause workflow"){
                        pendingControl=["op":paused ? "resume-workflow":"pause-workflow","revision":revision,"idea":idea,"stamp":stamp,"requestId":UUID().uuidString.lowercased()]
                    }.buttonStyle(.bordered).disabled(!online || account.busy || waiting=="waiting" || account.notice != nil)
                }
            }.frame(maxWidth:.infinity,alignment:.leading).padding().background(Color.panel,in:RoundedRectangle(cornerRadius:14))
        }
        .confirmationDialog("Apply this workflow change on your Mac?",isPresented:Binding(get:{pendingControl != nil},set:{if !$0{pendingControl=nil}}),presenting:pendingControl){ command in
            Button("Confirm"){Task{await account.perform{live=try await account.projectRequest(project,owner,"studio",command)}}}
        }
    }
    @ViewBuilder private var jobList:some View{
        Picker("Provider",selection:$kind){
            Text("OpenAI API").tag("codex")
            Text("ElevenLabs").tag("speech")
            Text("Tripo").tag("mesh")
        }
        let provider=kind=="codex" ? "openai":kind=="speech" ? "elevenlabs":"tripo"
        let enabled=account.connected.contains(provider)
        if kind=="codex" {Text(account.models["api"]?.id ?? "").font(.caption)}
        TextField("Request",text:$prompt,axis:.vertical).lineLimit(2...6).textFieldStyle(.roundedBorder)
        if !enabled{Text("Add this provider key in your account first.").foregroundStyle(.secondary)}
        Button("Start cloud job"){confirm=true}.buttonStyle(.borderedProminent)
            .disabled(!enabled || account.busy || prompt.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
            .confirmationDialog("Use your account’s provider key? Charges may apply.",isPresented:$confirm){
                Button("Start job"){submit()}
            }
        if !output.isEmpty {Text(output).textSelection(.enabled).font(.callout)}
        if jobs.isEmpty {Text("No jobs yet.").foregroundStyle(.secondary)}
        ForEach(jobs.indices,id:\.self){i in
            let job=jobs[i]
            HStack {
                VStack(alignment:.leading){Text(job["kind"] as? String ?? "Job");Text(job["status"] as? String ?? "").font(.caption).foregroundStyle(.secondary)}
                Spacer()
                if job["status"] as? String=="COMPLETE",let id=job["jobId"] as? String,UUID(uuidString:id) != nil{
                    Button("View result"){Task{await account.perform{
                        let r=try await account.projectRequest(project,owner,"jobs/"+id)
                        guard let data=r["result"] as? [String:Any] else{throw Issue.invalid}
                        output=data["text"] as? String ?? data["providerTask"] as? String ?? (data["mp3"] != nil ? "Audio generated.":String(describing:data["result"] ?? "Complete"))
                    }}}
                }
            }
            Divider()
        }
    }
    private func submit(){
        let text=prompt.trimmingCharacters(in:.whitespacesAndNewlines)
        let identity=kind+"\n"+text
        if pending?.0 != identity {pending=(identity,UUID().uuidString.lowercased())}
        guard let ticket=pending else{return}
        var body:[String:Any]=["kind":kind,"mode":kind=="codex" ? "api":"cloud","input":text,"requestId":ticket.1]
        if kind=="codex" {body["modelRevision"]=account.models["api"]?.revision ?? -1}
        Task{await account.perform{
            _ = try await account.projectRequest(project,owner,"jobs",body)
            pending=nil
            if prompt.trimmingCharacters(in:.whitespacesAndNewlines)==text {prompt=""}
            jobs=try await account.projectRequest(project,owner,"jobs")["jobs"] as? [[String:Any]] ?? []
        }}
    }
}

private struct AccountFiles: View {
    @ObservedObject var account:AccountCloud
    let owner:String
    let project:String
    @State private var directory=""
    @State private var rows=[[String:Any]]()
    @State private var limited=false
    @State private var loading=false
    @State private var error:String?
    var body:some View {
        VStack(alignment:.leading,spacing:12){
            HStack {
                if !directory.isEmpty {
                    Button{directory=directory.split(separator:"/").dropLast().joined(separator:"/")} label:{Image(systemName:"chevron.left")}
                }
                Text(directory.isEmpty ? "Repository":directory).font(.headline)
                Spacer()
                Button{Task{await load()}} label:{Image(systemName:"arrow.clockwise")}.disabled(loading)
            }
            if loading {ProgressView()}
            if let error{Text(error).foregroundStyle(.orange)}
            if limited {Text("This directory is too large to show in full.").font(.caption)}
            if !loading && rows.isEmpty && error==nil {Text("No visible files here.").foregroundStyle(.secondary)}
            ForEach(rows.indices,id:\.self){ index in
                let item=rows[index]
                if let name=item["name"] as? String,let path=item["path"] as? String {
                    if item["kind"] as? String=="dir" {
                        Button{directory=path}label:{Label(name,systemImage:"folder.fill")}
                    } else if let size=item["size"] as? Int, size<=96000 {
                        NavigationLink{AccountDocument(account:account,owner:owner,project:project,path:path).id(project+path)}
                            label:{Label(name,systemImage:"doc.text")}
                    } else {Label(name+" · Large file",systemImage:"doc").foregroundStyle(.secondary)}
                    Divider()
                }
            }
        }.task(id:directory){await load()}
    }
    private func load() async {
        let folder=directory
        rows=[];limited=false;loading=true;error=nil
        defer{if folder==directory{loading=false}}
        do{
            let reply=try await account.projectRequest(project,owner,"files",["action":"list","path":folder])
            guard directory==folder,!Task.isCancelled else{return}
            rows=reply["entries"] as? [[String:Any]] ?? []
            limited=reply["limited"] as? Bool == true
        }catch{if !Task.isCancelled && directory==folder{self.error="Couldn’t load this folder. Check GitHub access and try again."}}
    }
}

private struct AccountDocument: View {
    @ObservedObject var account:AccountCloud
    let owner:String
    let project:String
    let path:String
    @State private var draft=""
    @State private var base=""
    @State private var sha:String?
    @State private var busy=false
    @State private var status:String?
    @State private var confirm=false
    @State private var reload=false
    @Environment(\.dismiss) var dismiss
    var body:some View{
        VStack(alignment:.leading,spacing:10){
            Text(path).font(.caption).foregroundStyle(.secondary)
            if let status {Text(status).font(.callout).foregroundStyle(.orange)}
            if busy {ProgressView()}
            if sha != nil {
                TextEditor(text:$draft).font(.system(.footnote,design:.monospaced))
                    .autocorrectionDisabled().textInputAutocapitalization(.never).disabled(busy)
                HStack{
                    Button("Reload"){reload=true}
                    Spacer()
                    Button("Save to GitHub"){confirm=true}.buttonStyle(.borderedProminent)
                        .disabled(draft==base || draft.utf8.count>96000)
                }.disabled(busy)
            }else{Spacer()}
        }.padding().navigationTitle("Project file").navigationBarTitleDisplayMode(.inline)
        .navigationBarBackButtonHidden(busy || draft != base)
        .toolbar{if !busy && draft != base{Button("Discard edits",role:.destructive){reload=true}}}
        .task{await read()}
        .confirmationDialog("Commit this edit to your private repository?",isPresented:$confirm){
            Button("Save"){Task{await save()}}
        }
        .confirmationDialog("Discard this draft and reload from GitHub?",isPresented:$reload){
            Button("Reload",role:.destructive){Task{await read()}}
        }
    }
    private func read() async {
        guard !busy else{return};busy=true;defer{busy=false}
        do{
            let r=try await account.projectRequest(project,owner,"files",["action":"read","path":path])
            guard r["path"] as? String==path,let encoded=r["content"] as? String,
                  let bytes=Data(base64Encoded:encoded,options:.ignoreUnknownCharacters),!bytes.contains(0),
                  let value=String(data:bytes,encoding:.utf8),!value.hasPrefix("version https://git-lfs.github.com/spec"),
                  let hash=r["sha"] as? String else{throw Issue.invalid}
            draft=value;base=value;sha=hash;status=nil
        }catch{status="Couldn’t open this file. Only small UTF-8 text files can be edited here."}
    }
    private func save() async {
        guard !busy,let sha,draft != base,draft.utf8.count<=96000 else{return}
        let text=draft
        busy=true;defer{busy=false}
        do{
            let data:[String:Any]=["action":"save","path":path,"expectedSha":sha,"content":Data(text.utf8).base64EncodedString()]
            let r=try await account.projectRequest(project,owner,"files",data)
            guard r["path"] as? String==path,let newSHA=r["sha"] as? String else{throw Issue.invalid}
            self.sha=newSHA;base=text;status="Saved to GitHub."
        }catch Issue.conflict{status="A different version was saved. Your draft is still here. Copy your edits before reloading."}
        catch{status="Save unconfirmed. Keep this draft until you check GitHub."}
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
            if step == .signIn {Blueprint().frame(height:116)}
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
            Button{send()}label:{Text(step.rawValue).frame(maxWidth:.infinity)}.buttonStyle(.borderedProminent).foregroundStyle(Color.ink)
            if step == .signIn {
                Button("Create account"){account.change(.signUp)}.buttonStyle(.bordered)
                Button("Forgot password?"){account.change(.forgot)}
            }else{
                if step == .verify{Button("Resend code"){send(true)}}
                Button("Back to sign in"){account.change(.signIn)}
            }
        }.onChange(of:step){_,_ in password="";code=""}
    }
}
