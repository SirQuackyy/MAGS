import SwiftUI

struct ToolListing: Decodable {
    let role, tool: String
    let available: Bool
    let description: String?
    static let pinned = ["model_from_text","image_generate","sfx_generate","unity_run_tests"]
    static let titles = ["model_from_text":"Text to 3D model","model_from_image":"Image to 3D model",
                         "unity_run_tests":"Unity Run Tests","image_generate":"Generate image","sfx_generate":"Sound effects",
                         "codex":"Ask Codex","audio_generate":"Generate audio","voice_lines_generate":"Generate voice lines"]
    static let disciplines: [(String,String,String)] = [
        ("studio","Studio","square.grid.2x2"),("orchestrator","Orchestrator","sparkles"),
        ("3d-modeling","3D modeling","cube"),("2d-ui-design","Art & UI","paintpalette"),
        ("animation-rigging","Animation","figure.walk"),("audio-sound","Audio","waveform"),
        ("ideation-generalist","Design","pencil.and.ruler"),("unity-systems","Unity systems","gearshape.2"),
        ("qa-telemetry","QA & tests","checklist")
    ]
    static func name(_ role:String)->String {disciplines.first{$0.0==role}?.1 ?? role.replacingOccurrences(of:"-",with:" ").capitalized}
    static func icon(_ role:String)->String {disciplines.first{$0.0==role}?.2 ?? "wrench"}
    var title:String { Self.titles[tool] ?? tool.replacingOccurrences(of:"_",with:" ").capitalized }
}

struct ToolShelf:View {
    @EnvironmentObject var studio: Studio
    @EnvironmentObject var editor: EditorSession
    @State private var directory: Data?
    @State private var directoryScope:String?
    @State private var rows=[ToolListing]()
    @State private var query=""
    @State private var role=""
    @State private var browsing=false
    @State private var readyOnly=false
    @State private var message: String?
    private var tools: [String:[ToolListing]] { Dictionary(grouping:rows,by:\.tool) }
    private var results: [ToolListing] {
        let words=query.split(whereSeparator:\.isWhitespace)
        let matches=rows.filter { row in
            guard (role.isEmpty || role==row.role) && (!readyOnly || row.available) else {return false}
            let text=[row.tool,row.role,row.title,ToolListing.name(row.role),row.description ?? ""].joined(separator:" ")
            return words.allSatisfy {text.localizedCaseInsensitiveContains(String($0))}
        }
        return Dictionary(grouping:matches,by:\.tool).values.compactMap { $0.first(where:\.available) ?? $0.first }
            .sorted{$0.title.localizedStandardCompare($1.title) == .orderedAscending}
    }
    private var roles: [String] {
        let seen=Set(rows.map(\.role)), standard=ToolListing.disciplines.map{$0.0}
        return standard.filter(seen.contains) + seen.subtracting(standard).sorted()
    }
    var body: some View {
        VStack(spacing:0) {
            ScrollView {
                LazyVStack(alignment:.leading,spacing:13) {
                    HStack {
                        Text("Tools").font(.title2.bold())
                        Spacer()
                        StageLabel(title:"Studio & cloud")
                        Button {Task {await load()}} label:{Image(systemName:"arrow.clockwise").frame(width:40,height:40)}
                            .accessibilityLabel("Refresh available tools")
                    }
                    HStack {
                        Image(systemName:"magnifyingglass").foregroundStyle(Color.quiet)
                        TextField("Find a tool or agent…",text:$query).font(.body).autocorrectionDisabled().textInputAutocapitalization(.never)
                        if !query.isEmpty { Button {query=""} label: {Image(systemName:"xmark.circle.fill")}.accessibilityLabel("Clear search") }
                    }.padding(.horizontal,12).frame(minHeight:44).background(Color.chrome,in:RoundedRectangle(cornerRadius:8))
                    if let scope=studio.space?.scope {
                        NavigationLink {
                            StudioPanelBrowser(scope:scope,rows:directoryScope==scope ? rows:[],directory:directoryScope==scope ? directory:nil)
                        } label:{
                            HStack {
                                Label("Studio panels",systemImage:"square.grid.2x2").font(.headline)
                                Spacer()
                                Text(String(StudioPanel.bundled.count)).foregroundStyle(.secondary)
                                Image(systemName:"chevron.right")
                            }.frame(minHeight:44)
                        }
                    }
                    if let message { Text(message).foregroundStyle(.orange);Button("Try again"){Task{await load()}} }
                    if directory==nil && message==nil { ProgressView("Loading tools…") }
                    if browsing || !query.isEmpty || !role.isEmpty {
                        HStack {
                            Menu {
                                Button("All disciplines"){role=""}
                                ForEach(roles,id:\.self) { r in Button(ToolListing.name(r)){role=r} }
                            } label:{Label(role.isEmpty ? "All disciplines" : ToolListing.name(role),systemImage:"line.3.horizontal.decrease")}
                            Spacer()
                            Button("Reset"){query="";role="";browsing=false;readyOnly=false}
                        }.frame(minHeight:40)
                        Toggle("Ready to run only",isOn:$readyOnly)
                        let matches=results
                        Text("\(matches.count) tools").font(.caption).foregroundStyle(Color.quiet)
                        ForEach(matches,id:\.tool) { row in link(row);Divider() }
                        if matches.isEmpty { ContentUnavailableView("No matches",systemImage:"magnifyingglass",description:Text("Search by tool, role or description.")) }
                    } else if !rows.isEmpty {
                        HStack {
                            Text("Pinned").font(.headline)
                            Spacer()
                            Button("All \(tools.count) tools"){browsing=true}.frame(minHeight:36)
                        }
                        VStack(spacing:0) {
                            ForEach(ToolListing.pinned,id:\.self) { key in
                                if let list=tools[key],let row=list.first(where:\.available) ?? list.first {
                                    link(row).padding(.horizontal,12)
                                    if key != ToolListing.pinned.last { Divider() }
                                }
                            }
                        }.background(Color.panel,in:RoundedRectangle(cornerRadius:10))
                        Text("Browse by discipline").font(.headline).padding(.top,5)
                        LazyVGrid(columns:[GridItem(.adaptive(minimum:143),spacing:9)],spacing:9) {
                            ForEach(roles,id:\.self) { r in
                                Button { role=r } label: {
                                    Label(ToolListing.name(r),systemImage:ToolListing.icon(r))
                                        .font(.footnote.weight(.medium)).frame(maxWidth:.infinity,alignment:.leading)
                                }.buttonStyle(EditorButton())
                            }
                        }
                    }
                    NavigationLink {CloudTools()} label:{ Label("Quick generators",systemImage:"wand.and.stars").frame(minHeight:44) }
                    NavigationLink {WorkerToolLibrary()} label:{Label("Full directory and setup details",systemImage:"list.bullet").frame(minHeight:44)}
                }.padding(.horizontal,15).padding(.bottom,15)
            }.refreshable {await load()}.scrollDismissesKeyboard(.interactively)
            HStack {
                NavigationLink { Board() } label:{ Label("Jobs & artifacts",systemImage:"tray.full").frame(minHeight:46) }
                Spacer()
                NavigationLink { ProjectLibrary() } label:{ Label("Shared library",systemImage:"books.vertical").frame(minHeight:46) }
            }.font(.footnote.weight(.medium)).padding(.horizontal,15).background(Color.chrome)
        }.background(Color.ink).toolbar(.hidden,for:.navigationBar)
            .task(id:studio.space?.scope){
                if directoryScope != studio.space?.scope { directory=nil;rows=[];message=nil;role="";directoryScope=nil }
                if directory==nil {await load()}
            }
    }
    private func link(_ row:ToolListing) -> some View {
        NavigationLink {
            WorkerToolLibrary(initial:row.tool,preferredRole:row.role,seed:directory)
        } label:{
            HStack(spacing:12) {
                Image(systemName:ToolListing.icon(row.role)).foregroundStyle(Color.linkBlue).frame(width:22)
                VStack(alignment:.leading,spacing:3) {
                    Text(row.title).font(.subheadline.weight(.semibold))
                    Text(ToolListing.name(row.role)+(row.available ? "" : " · Setup needed")).font(.caption).foregroundStyle(row.available ? Color.quiet:.orange)
                }
                Spacer()
                Image(systemName:"chevron.right").foregroundStyle(Color.quiet).font(.caption)
            }.frame(minHeight:58).contentShape(Rectangle())
        }.buttonStyle(.plain)
    }
    private func load() async {
        guard let scope=studio.space?.scope else {return}
        do {
            let data=try await studio.client().toolDirectory()
            let items=try JSONDecoder().decode([ToolListing].self,from:data)
            guard !Task.isCancelled,scope==studio.space?.scope else {return}
            directoryScope=scope;rows=items;directory=data;message=items.isEmpty ? "No tools were returned for this account.":nil
        } catch {if !Task.isCancelled,scope==studio.space?.scope {directoryScope=nil;rows=[];directory=nil;message=error.localizedDescription}}
    }
}

private struct StudioPanelBrowser:View {
    @EnvironmentObject private var studio:Studio
    let scope:String
    let rows:[ToolListing]
    let directory:Data?
    @State private var search=""
    @State private var runnable=false
    private let panels=StudioPanel.bundled
    private var available:Set<String>{Set(rows.filter(\.available).map(\.tool))}
    var body:some View {
        List {
            if studio.space?.scope != scope {
                ContentUnavailableView("Workspace changed",systemImage:"arrow.clockwise",description:Text("Reopen Tools in the current project."))
            } else if panels.isEmpty {
                ContentUnavailableView("Panel index unavailable",systemImage:"list.bullet.rectangle")
            } else {
                let keys=Set(panels.flatMap(\.tools))
                let ready=available.intersection(keys)
                let shown=panels.filter{$0.matches(search) && (!runnable || !ready.isDisjoint(with:$0.tools))}
                Section {
                    LabeledContent("Desktop panels",value:String(panels.count))
                    LabeledContent("Mapped tools",value:String(keys.count))
                    if directory != nil {
                        Toggle("With runnable tools · "+String(ready.count),isOn:$runnable)
                    } else {
                        Label("Tool availability needs a connection",systemImage:"icloud.slash").foregroundStyle(.orange)
                    }
                } footer:{Text("Select a panel to find its tools, phone actions and related work. Availability comes from this workspace’s tool directory.")}
                if shown.isEmpty {Text("No panels match these filters.").foregroundStyle(.secondary)}
                ForEach(Set(shown.map(\.group)).sorted(),id:\.self) { group in
                    Section(group) {
                        ForEach(shown.filter{$0.group==group}) { panel in
                            NavigationLink {
                                StudioPanelDetail(panel:panel,scope:scope,rows:rows,directory:directory)
                            } label:{
                                VStack(alignment:.leading,spacing:4) {
                                    Text(panel.title).font(.headline)
                                    Text(panel.canvas).font(.caption).foregroundStyle(.secondary)
                                    if !panel.tools.isEmpty && directory != nil {
                                        let count=ready.intersection(panel.tools).count
                                        Text("\(count) of \(panel.tools.count) tools available")
                                            .font(.caption).foregroundStyle(count>0 ? Color.signal:Color.quiet)
                                    }
                                }.padding(.vertical,3)
                            }
                        }
                    }
                }
            }
        }.scrollContentBackground(.hidden).background(Color.ink).navigationTitle("Studio panels")
            .searchable(text:$search,prompt:"Panel, action or tool")
    }
}

private struct StudioPanelDetail:View {
    @EnvironmentObject private var studio:Studio
    @EnvironmentObject private var editor:EditorSession
    let panel:StudioPanel
    let scope:String
    let rows:[ToolListing]
    let directory:Data?
    @State private var selected:String?
    private var current:StudioPanel {
        StudioPanel.bundled.first{$0.id==selected} ?? panel
    }
    var body:some View {
        List {
            if studio.space?.scope != scope {
                Text("The workspace changed. Return to Tools for its current actions.")
            } else {
                Section("Desktop workflow") {
                    LabeledContent("Start with",value:current.selection)
                    LabeledContent("Preview",value:current.canvas)
                    LabeledContent("Inspect",value:current.inspector)
                }
                Section("On this phone") { shortcuts }
                if !current.tools.isEmpty {
                    Section {
                        ForEach(current.tools,id:\.self){key in choices(key)}
                    } header:{Text("Tools")} footer:{
                        Text("Open a role to inspect its inputs and execution route. Setup and permissions still apply. Opening a tool does not run it.")
                    }
                }
                let related=StudioPanel.bundled.filter{current.next.contains($0.id)}
                if !related.isEmpty {
                    Section("Related panels") {
                        ForEach(related){next in
                            Button {selected=next.id} label:{Label(next.title,systemImage:"arrow.right.circle")}
                        }
                        if selected != nil {Button("Return to "+panel.title){selected=nil}}
                    }
                }
            }
        }.id(current.id).scrollContentBackground(.hidden).background(Color.ink).navigationTitle(current.title).navigationBarTitleDisplayMode(.inline)
    }
    @ViewBuilder private var shortcuts:some View {
        NavigationLink {PanelFiles(panel:current,scope:scope)} label:{
            Label("Preview project files",systemImage:"doc.text.magnifyingglass")
        }
        switch current.id {
        case "workflows","blueprint","devlog":NavigationLink("Open workflows"){WorkflowBoard()}
        case "backlog","pitches":NavigationLink("Open backlog"){WorkflowBoard(initial:.backlog)}
        case "activity":NavigationLink("Inspect live workflows"){LiveWorkflows()}
        case "review","agent-review":NavigationLink("Review and approve"){ReviewCenter()}
        case "devices":NavigationLink("Paired desktops"){List{DesktopControlSection(reviewsOnly:false)}.navigationTitle("Devices")}
        case "workspace":NavigationLink("Browse repository"){RepositoryPanel(scope:scope)}
        case "checkpoints":
            NavigationLink("Review agent checkpoints") { AgentCheckpointDesktops(scope: scope) }
            NavigationLink("Browse synced project files") { RepositoryPanel(scope: scope) }
        case "forge":NavigationLink("Browse the shared library"){ProjectLibrary()}
        case "usage","performance","release","jam","crashes":NavigationLink("Project reports"){ProjectReports()}
        case "levels","sketch-level":NavigationLink("Open level generator"){LevelLab()}
        case "settings","setup":NavigationLink("Account and settings"){Account()}
        case "tools":NavigationLink("Tool directory"){WorkerToolLibrary()}
        case "chat","home":Button("Open composer"){editor.compose(plan:false)}.disabled(editor.sending)
        default:NavigationLink("View jobs and outputs"){Board()}
        }
        if current.id != "workflows" {
            NavigationLink {PanelPlan(panel:current,scope:scope)} label:{
                Label("Plan work in "+current.title,systemImage:"square.and.pencil")
            }
        }
    }
    @ViewBuilder private func choices(_ key:String)->some View {
        let choices=rows.filter{$0.tool==key}
        if choices.isEmpty {
            NavigationLink {PanelPlan(panel:current,scope:scope,tool:key)} label:{
                VStack(alignment:.leading,spacing:4) {
                    Text(ToolListing.titles[key] ?? key.replacingOccurrences(of:"_",with:" ").capitalized)
                    Text(directory==nil ? "Availability unknown" : "Not offered by this workspace").font(.caption).foregroundStyle(Color.quiet)
                    Text("Draft a plan").font(.caption).foregroundStyle(Color.linkBlue)
                }
            }
        } else {
            ForEach(choices,id:\.role) { row in
                NavigationLink {WorkerToolLibrary(initial:key,preferredRole:row.role,seed:directory)} label:{
                    VStack(alignment:.leading,spacing:4) {
                        Text(row.title)
                        Text(ToolListing.name(row.role)+" · "+(row.available ? "Open tool":"Setup needed"))
                            .font(.caption).foregroundStyle(row.available ? Color.signal:Color.orange)
                    }
                }
            }
        }
    }
}

private struct AgentCheckpointDesktops: View {
    @EnvironmentObject private var studio: Studio
    let scope: String

    var body: some View {
        List {
            if let space = studio.space, space.scope == scope {
                let feeds = Set(space.visible.compactMap { DesktopActivity.feedID(from: $0.path) }).sorted()
                Section {
                    ForEach(feeds, id: \.self) { feed in
                        NavigationLink {
                            AgentCheckpointReview(scope: scope, feed: feed)
                        } label: {
                            Label(studio.desktopName(feed), systemImage: "desktopcomputer")
                        }
                    }
                    if feeds.isEmpty {
                        Text("No desktop workflows have synced to this workspace yet.")
                    }
                } header: { Text("Choose the Mac that ran the task") } footer: {
                    Text("Compare saved agent work. Only the owning Mac can restore a task. Synced project files are separate.")
                }
            } else {
                Text("The workspace changed. Reopen Checkpoints from Tools.")
            }
        }.navigationTitle("Agent checkpoints")
    }
}

// Capture one visit to one report. The desktop session observed by this phone
// is a change guard only. The historical report itself has no live session.
struct AgentCheckpointReview: View {
    @EnvironmentObject private var studio: Studio
    let scope, feed: String
    var idea: String? = nil
    var task: String? = nil
    @State private var pinned: AgentCheckpointSource?
    @State private var expired = false
    @State private var retry = 0
    @State private var result: Result<AgentCheckpointSource.Summary?, Error>?
    @State private var selected: AgentCheckpointSource.Summary.Selection?

    private var source: AgentCheckpointSource? {
        guard let base = studio.space, base.scope == scope, studio.paired,
              let file = studio.savedResults?.journal.file else { return nil }
        return AgentCheckpointSource(account: Data(file.absoluteString.utf8).digest,
            space: base, feed: feed, devices: studio.devices, idea: idea, task: task)
    }

    var body: some View {
        List {
            if expired || (pinned != nil && pinned != source) {
                Label("This workspace, desktop session or report changed. Go back and reopen the review.",
                      systemImage: "arrow.clockwise").foregroundStyle(.orange)
            } else if let current = source {
                Section {
                    Label(studio.desktopName(feed), systemImage: "desktopcomputer")
                    Text("Historical comparison only. A current restore check requires this Mac.")
                    if current.session == nil {
                        Label("No active desktop session verified.", systemImage: "clock")
                            .foregroundStyle(.secondary)
                    }
                }
                switch result {
                case .success(let summary?):
                    content(summary)
                case .success(nil):
                    Text("This desktop report doesn’t include agent checkpoints. Open Checkpoints on the owning Mac.")
                case .failure:
                    Label("Couldn’t verify this report. Check your connection and the owning Mac.",
                          systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                    Button("Retry reading report") { retry += 1 }
                case nil:
                    ProgressView("Checking saved comparisons…")
                }
            } else {
                Text("No matching desktop report is available. Sync this workspace with the owning Mac, then reopen Checkpoints.")
            }
        }
        .navigationTitle("Agent checkpoints")
        .navigationBarTitleDisplayMode(.inline)
        .onChange(of: source) { _, new in
            if let pinned {
                if new != pinned { expired = true; result = nil }
            } else if new != nil { retry += 1 }
        }
        .task(id: retry) { await load() }
    }

    private func load() async {
        guard !expired, let base = studio.space, let ticket = source,
              pinned == nil || pinned == ticket else { return }
        pinned = ticket
        result = nil
        do {
            let index = try await studio.reviews(in: base)
            try Task.checkCancellation()
            guard !expired, source == ticket else { return }
            let client = try await studio.client()
            try Task.checkCancellation()
            guard !expired, source == ticket else { return }
            let data = try await client.contents(ticket.report, in: base)
            try Task.checkCancellation()
            guard !expired, let space = studio.space else { return }
            result = .success(try ticket.review(data, current: source, index: index, space: space))
        } catch {
            if !Task.isCancelled && !expired && source == ticket { result = .failure(error) }
        }
    }

    @ViewBuilder private func content(_ summary: AgentCheckpointSource.Summary) -> some View {
        Section {
            LabeledContent("Report captured") {
                Text(Date(timeIntervalSince1970: Double(summary.captured) / 1000), format: .dateTime.year().month().day().hour().minute())
            }
            if summary.truncated { Text("Only recent checkpoints are included. See the full history on the Mac.") }
            if summary.unmatched > 0 {
                Text("Some checkpoints no longer match a unique task in this workflow history.").foregroundStyle(.orange)
            }
            if summary.rows.isEmpty { Text("No matching checkpoints in this report.") }
        }
        if let selected {
            Section {
                Button { self.selected = nil } label: {
                    Label("Return to report", systemImage: "list.bullet")
                }
                if let history = summary.history(selected) {
                    HStack {
                        Button("Earlier") { self.selected = history.earlier }
                            .disabled(history.earlier == nil)
                        Spacer()
                        Text("Step \(history.current.point.step)").monospacedDigit()
                        Spacer()
                        Button("Later") { self.selected = history.later }
                            .disabled(history.later == nil)
                    }.buttonStyle(.borderless).frame(minHeight: 44)
                }
            } footer: { Text("Only steps for this task in the saved report are shown. Some steps may be missing.") }
            if let history = summary.history(selected) {
                Section {
                    AgentCheckpointPoint(row: history.current).id(history.current.id)
                } header: { Text(history.current.workflow) }
            } else {
                Text("That step is unavailable in this report.").foregroundStyle(.orange)
            }
        } else {
            ForEach(summary.rows) { row in
                Section {
                    AgentCheckpointPoint(row: row)
                    let ticket = summary.selection(row)
                    if let history = summary.history(ticket), history.count > 1 {
                        Button("Browse \(history.count) steps for this task") { selected = ticket }
                    }
                } header: { Text(row.workflow) }
            }
        }
        Section("Restore on Mac") {
            Text("Open Checkpoints on the owning Mac. Match the workflow, task, step and saved commit. Review the file changes and affected tasks again before restoring. Work may restart.")
        }
    }
}

private struct AgentCheckpointPoint: View {
    let row: AgentCheckpointSource.Summary.Row
    private var point: AgentCheckpointSource.Point { row.point }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(row.title).font(.headline)
            Text(row.role + " · Step \(point.step)").font(.subheadline).foregroundStyle(.secondary)
            switch point.state {
            case .reviewed:
                Label("Compared on Mac", systemImage: "arrow.left.arrow.right")
            case .blocked:
                Label("Restore blocked at capture. Check the Mac for details.", systemImage: "lock").foregroundStyle(.orange)
            case .unavailable:
                Label("Comparison unavailable. Check the task on the Mac.", systemImage: "questionmark.circle")
            case .unconfirmed:
                Label("Restore unconfirmed. Check recovery on the Mac before retrying.", systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
            }
        }
        if let files = point.files, let reset = point.reset, let thread = point.thread {
            LabeledContent("Files affected", value: String(files))
            LabeledContent("Tasks to reset", value: String(reset))
            LabeledContent("Revert agent thread", value: thread ? "Yes" : "No")
        }
        DisclosureGroup("Step \(point.step) · " + String(point.snapshot.prefix(10))) {
            revision("Workflow", point.idea)
            revision("Task", point.task)
            revision("Saved commit", point.snapshot)
            if let head = point.head { revision("Task commit at capture", head) }
            if let parent = point.parent { revision("Checkpoint parent", parent) }
        }
    }

    private func revision(_ label: String, _ value: String) -> some View {
        VStack(alignment: .leading) {
            Text(label).foregroundStyle(.secondary)
            Text(value).font(.caption.monospaced()).textSelection(.enabled)
        }
    }
}

// Reuse the checkpoint viewer, including its digest checks and per-file actions.
// Match by extension for suggestions only. Search can include all visible files.
private struct PanelFiles:View {
    @EnvironmentObject private var studio:Studio
    let panel:StudioPanel
    let scope:String
    @State private var search=""
    @State private var all=false
    var body:some View {
        List {
            if let base=studio.space,base.scope==scope {
                let matches=base.visible.filter{search.isEmpty || $0.path.localizedCaseInsensitiveContains(search)}
                let related=matches.filter{panel.suggests($0.path)}
                let shown=all || related.isEmpty ? matches:related
                Section {
                    if !related.isEmpty {
                        Toggle("All project files",isOn:$all)
                    } else if !matches.isEmpty {
                        Text("No related files found. Showing all matches.").font(.footnote).foregroundStyle(Color.quiet)
                    }
                } header:{Text("Checkpoint "+String(base.head.revision)+" · "+String(shown.count)+" files")}
                if shown.isEmpty {
                    ContentUnavailableView("No matching files",systemImage:"doc.text.magnifyingglass")
                }
                ForEach(shown) { entry in
                    NavigationLink {
                        if studio.space?.scope==scope && studio.space?.head==base.head {
                            FileDetail(space:base,entry:entry).id(entry.blob?.h)
                        } else { Text("The checkpoint changed. Reopen the file from the current list.") }
                    } label:{
                        VStack(alignment:.leading,spacing:5) {
                            Text((entry.path as NSString).lastPathComponent).font(.headline)
                            Text((entry.path as NSString).deletingLastPathComponent).font(.caption).foregroundStyle(Color.quiet)
                        }
                    }.listRowBackground(Color.panel)
                }
            } else { Text("Reopen this panel in the current workspace.") }
        }.navigationTitle(panel.title+" files").navigationBarTitleDisplayMode(.inline)
            .searchable(text:$search,prompt:"Name or project path")
            .scrollContentBackground(.hidden).background(Color.ink)
    }
}

private struct PanelPlan:View {
    @EnvironmentObject private var studio:Studio
    @EnvironmentObject private var editor:EditorSession
    let panel:StudioPanel
    let scope:String
    var tool:String?=nil
    @State private var goal=""
    @State private var initialHead:Pointer?
    private var brief:String? {panel.brief(goal:goal,tool:tool)}
    private var current:Bool {studio.space?.scope==scope && initialHead != nil && studio.space?.head==initialHead}
    private var occupied:Bool {!editor.draft.isEmpty || editor.attachment != nil}
    var body:some View {
        Form {
            Section {
                TextField("What should change?",text:$goal,axis:.vertical).lineLimit(3...8)
                if let tool {Text(tool).font(.caption.monospaced()).textSelection(.enabled)}
            } header:{Text(panel.title)} footer:{
                Text("Draft a blueprint for review. Tool access, budgets and approvals still apply. This does not run a tool.")
            }
            if let brief {
                Section("Plan request") {Text(brief).textSelection(.enabled)}
            } else if !goal.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty {
                Text("Use a short description of the work. Submit decisions from Review.").foregroundStyle(.orange)
            }
            Section {
                if !current {
                    Label("The checkpoint changed. Reopen the panel to start again.",systemImage:"clock").foregroundStyle(.orange)
                } else if occupied {
                    Text("Your composer already has a draft or attachment. Finish it before starting a new request.")
                    Button("Return to existing draft"){editor.compose()}.disabled(editor.sending)
                } else {
                    Button {
                        guard current,!occupied,!editor.sending,let brief else{return}
                        editor.draft=brief
                        editor.compose(plan:true)
                    } label:{Label("Review in composer",systemImage:"arrow.right.circle")}
                        .disabled(brief==nil || editor.sending)
                }
            } footer:{Text("Choose a paired Mac or a supported cloud worker in the composer. Nothing is sent until you confirm there.")}
        }.navigationTitle("Plan work").navigationBarTitleDisplayMode(.inline)
            .onAppear{if initialHead==nil,studio.space?.scope==scope{initialHead=studio.space?.head}}
            .scrollContentBackground(.hidden).background(Color.ink)
    }
}
