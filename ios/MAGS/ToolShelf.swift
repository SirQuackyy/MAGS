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
    static func name(_ role:String)->String {
        if let name=disciplines.first(where:{$0.0==role})?.1 {return name}
        let caps=["ui","vfx","qa","ux","ai","2d","3d"]
        return role.replacingOccurrences(of:"-",with:" ").split(separator:" ").map{caps.contains($0.lowercased()) ? $0.uppercased():$0.capitalized}.joined(separator:" ")
    }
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
    @AppStorage("phone.readyTools") private var readyOnly=false
    @AppStorage("phone.pinnedTools") private var pins=ToolListing.pinned.joined(separator:"|")
    @AppStorage(PhoneView.density) private var density=ListDensity.standard
    @State private var editing=false
    private var ordered:[String] { pins.split(separator:"|").map(String.init) }
    private var pinnedRows:[ToolListing] {
        let map=tools
        return ordered.compactMap { key in
            guard let list=map[key] else{return nil}
            return list.first(where:\.available) ?? (readyOnly ? nil:list.first)
        }
    }
    private func toggle(_ key:String){
        var next=ordered
        if next.contains(key) {next.removeAll{$0==key}}else{next.append(key)}
        pins=next.joined(separator:"|")
    }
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
        ScrollView {
            LazyVStack(alignment:.leading,spacing:10) {
                WorkspaceTitle(title:"Tools") {
                    Button("Edit"){editing=true}.font(.headline).frame(minWidth:44,minHeight:44)
                        .accessibilityLabel("Edit pinned tools")
                }
                LookupField(label:"Find a tool or role",query:$query)
                if let message {
                    Text(message).foregroundStyle(Color.caution)
                    Button("Try again"){Task{await load()}}.frame(minHeight:44)
                }
                if directory==nil && message==nil { ProgressView("Loading tools…") }
                if browsing || !query.isEmpty || !role.isEmpty {
                    availability
                    catalog
                } else {favorites}
            }.padding(.horizontal,20).padding(.vertical,10)
        }.background(Color.ink).refreshable {await load()}.scrollDismissesKeyboard(.interactively)
            .toolbar(.hidden,for:.navigationBar)
            .task(id:studio.space?.scope){
                if directoryScope != studio.space?.scope { directory=nil;rows=[];message=nil;role="";directoryScope=nil }
                if directory==nil {await load()}
            }
            .sheet(isPresented:$editing){PinEditor(rows:rows,pins:$pins)}
    }
    private var availability:some View {
        Toggle("Ready to run only",isOn:$readyOnly).frame(minHeight:44)
    }
    @ViewBuilder private var catalog:some View {
        HStack {
            Menu {
                Button("All roles"){role=""}
                ForEach(roles,id:\.self){r in Button(ToolListing.name(r)){role=r}}
            } label:{Label(role.isEmpty ? "All roles":ToolListing.name(role),systemImage:"line.3.horizontal.decrease")}
            Spacer()
            Button("Done"){query="";role="";browsing=false}
        }.frame(minHeight:44)
        let matches=results
        Text("\(matches.count) tools").font(.subheadline).foregroundStyle(Color.quiet)
        ForEach(matches,id:\.tool){row in
            HStack(spacing:0) {
                link(row)
                Button {toggle(row.tool)} label:{
                    Image(systemName:ordered.contains(row.tool) ? "pin.fill":"pin").frame(width:44,height:44)
                }.accessibilityLabel((ordered.contains(row.tool) ? "Unpin ":"Pin ")+row.title)
            }
            Divider()
        }
        if matches.isEmpty && directory != nil {
            ContentUnavailableView("No matching tools",systemImage:"magnifyingglass",description:Text(readyOnly ? "Try turning off Ready to run only.":"Search by tool, role or description."))
        }
        NavigationLink {WorkerToolLibrary()} label:{browseRow("Directory & setup","list.bullet")}
    }
    @ViewBuilder private var favorites:some View {
        if directory != nil {
            Text("Pinned").font(.title2.bold()).padding(.top,12)
            if pinnedRows.isEmpty {
                Text(readyOnly && !ordered.isEmpty ? "No pinned tools are ready.":"Tap Edit to pin your most used tools.")
                    .foregroundStyle(Color.quiet)
            }
            VStack(spacing:0) {
                ForEach(pinnedRows,id:\.tool){ row in
                    link(row)
                    if row.tool != pinnedRows.last?.tool {Divider().padding(.leading,46)}
                }
            }
        }
        availability
        HStack {
            Text("Browse").font(.title2.bold());Spacer()
            Button("All tools"){browsing=true}.font(.headline).frame(minHeight:44)
        }.padding(.top,8)
        VStack(spacing:0) {
            if let scope=studio.space?.scope {
                NavigationLink {
                    StudioPanelBrowser(scope:scope,rows:directoryScope==scope ? rows:[],directory:directoryScope==scope ? directory:nil)
                } label:{browseRow("Studio panels","square.grid.2x2")}
                Divider().padding(.leading,46)
            }
            NavigationLink {Board()} label:{browseRow("Jobs & artifacts","square.stack.3d.up")}
            Divider().padding(.leading,46)
            NavigationLink {ProjectLibrary()} label:{browseRow("Shared library","books.vertical")}
            Divider().padding(.leading,46)
            NavigationLink {CloudTools()} label:{browseRow("Quick generators","wand.and.stars")}
        }.buttonStyle(.plain)
    }
    private func browseRow(_ title:String,_ symbol:String)->some View {
        HStack(spacing:14) {
            Image(systemName:symbol).font(.title3).frame(width:32)
            Text(title).font(.body.weight(.medium))
            Spacer()
            Image(systemName:"chevron.right").font(.footnote).foregroundStyle(Color.quiet)
        }.frame(minHeight:44+density.spacing).contentShape(Rectangle())
    }
    private func link(_ row:ToolListing) -> some View {
        NavigationLink {
            WorkerToolLibrary(initial:row.tool,preferredRole:row.role,seed:directory)
        } label:{
            HStack(spacing:14) {
                Image(systemName:ToolListing.icon(row.role)).font(.title2).foregroundStyle(Color.linkBlue).frame(width:32)
                VStack(alignment:.leading,spacing:3) {
                    Text(row.title).font(.headline)
                    Text(ToolListing.name(row.role)+(row.available ? "" : " · Setup needed")).font(.subheadline).foregroundStyle(row.available ? Color.quiet:.caution)
                }
                Spacer()
                Image(systemName:"chevron.right").foregroundStyle(Color.quiet).font(.caption)
            }.padding(.vertical,density.spacing).frame(minHeight:52).contentShape(Rectangle())
        }.buttonStyle(.plain).contextMenu{
            Button {toggle(row.tool)} label:{
                Label(ordered.contains(row.tool) ? "Unpin":"Pin",systemImage:ordered.contains(row.tool) ? "pin.slash":"pin")
            }
        }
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
        case "workflows","blueprint","devlog":NavigationLink("Open Runs"){RunsHome()}
        case "backlog","pitches":NavigationLink("Open backlog"){BacklogView()}
        case "activity":NavigationLink("View runs"){RunsHome()}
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
            Section {
                NavigationLink {
                    WorkflowStepsView(scope:scope,panel:panel,tool:tool,goal:goal)
                } label:{ Label("Add to workflow",systemImage:"plus.rectangle.on.rectangle") }
                .disabled(!current || editor.sending)
            } footer:{Text("Build a plan with separate inputs and review requirements for each step. Requires a desktop that supports task contracts.")}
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
            } footer:{Text("Choose a paired desktop or a supported cloud worker in the composer. Nothing is sent until you confirm there.")}
        }.navigationTitle("Plan work").navigationBarTitleDisplayMode(.inline)
            .onAppear{if initialHead==nil,studio.space?.scope==scope{initialHead=studio.space?.head}}
            .scrollContentBackground(.hidden).background(Color.ink)
    }
}

private struct WorkflowStepsView:View{
    @EnvironmentObject private var studio:Studio
    @EnvironmentObject private var editor:EditorSession
    let scope:String
    @State private var goal:String
    @State private var steps:[WorkflowDraftStep]
    @State private var head:Pointer?
    @State private var profile:Profile?
    @State private var selected:String?
    init(scope:String,panel:StudioPanel,tool:String?,goal:String){
        self.scope=scope
        _goal=State(initialValue:goal)
        _steps=State(initialValue:[WorkflowDraftStep(panel:panel,tool:tool)])
    }
    private var desktops:[DesktopDevice]{studio.devices.filter{$0.ready && $0.stepContractVersion==1}}
    private var candidate:DesktopDevice?{desktops.first{$0.feed==selected}}
    private var brief:String?{try? WorkflowDraftStep.brief(goal:goal,steps:steps)}
    private var current:Bool{studio.space?.scope==scope && head != nil && head==studio.space?.head && profile != nil && profile==studio.profile}
    private var canWrite:Bool{current && !editor.sending && editor.draft.isEmpty && editor.attachment==nil && candidate != nil}
    var body:some View {
        Form {
            Section("Workflow goal"){
                TextField("Describe the outcome",text:$goal,axis:.vertical).lineLimit(2...5)
            }
            ForEach($steps){ $step in
                Section(step.panel.title){
                    TextField("Instructions for this step",text:$step.notes,axis:.vertical).lineLimit(1...5)
                    if !step.panel.tools.isEmpty {
                        Picker("Requirement",selection:$step.intent){
                            ForEach(WorkflowDraftStep.Intent.allCases){kind in Text(kind.label).tag(kind)}
                        }
                        if step.intent == .method || step.intent == .preferred {
                            Picker("Tool",selection:$step.method){
                                ForEach(step.panel.tools,id:\.self){name in Text(name).tag(name)}
                            }
                        }
                    } else {Label("Manual review",systemImage:"person.badge.shield.checkmark")}
                    if steps.first?.id != step.id {Toggle("Wait for the previous step",isOn:$step.afterPrevious)}
                    if steps.count>1 {
                        Button("Remove step",role:.destructive){
                            if let i=steps.firstIndex(where:{$0.id==step.id}){
                                steps.remove(at:i)
                                if i<steps.count{steps[i].afterPrevious=false}
                            }
                        }
                    }
                }
            }
            Section {
                Menu("Add another step",systemImage:"plus.circle") {
                    ForEach(StudioPanel.bundled){item in
                        Button(item.title){steps.append(WorkflowDraftStep(panel:item))}
                    }
                }.disabled(steps.count>=128)
            } footer:{Text("Independent tasks can run together. Required outputs need a verified artifact. Required methods need a saved tool receipt. Manual review keeps the final merge for you.")}
            Section("Execution desktop"){
                if !current {Text("The project or checkpoint changed. Reopen Tools to review the current version.")}
                else if desktops.isEmpty {Text("Connect a desktop with workflow step support. Your draft stays here.")}
                else {
                    Picker("Desktop",selection:$selected){
                        Text("Choose desktop").tag(String?.none)
                        ForEach(desktops){desktop in Text(desktop.name).tag(Optional(desktop.feed))}
                    }
                }
                if !editor.draft.isEmpty || editor.attachment != nil {Text("The composer already has a draft. Finish it before sending another.")}
                if brief==nil && !goal.isEmpty {Text("Shorten this request or remove any approval instructions.").foregroundStyle(.orange)}
                Button("Review in composer"){
                    guard canWrite,let candidate,let brief else{return}
                    editor.feed=candidate.feed
                    editor.draft=brief
                    editor.compose(plan:true)
                }.disabled(!canWrite || brief==nil)
            }
        }.navigationTitle("Workflow steps").navigationBarTitleDisplayMode(.inline)
        .onAppear{
            guard head==nil,studio.space?.scope==scope else{return}
            head=studio.space?.head
            profile=studio.profile
            if desktops.count==1 {selected=desktops[0].feed}
        }
    }
}

private struct PinEditor:View {
    let rows:[ToolListing]
    @Binding var pins:String
    @Environment(\.dismiss) private var dismiss
    @State private var query=""
    private var keys:[String] {pins.split(separator:"|").map(String.init)}
    private var names:[String:String] {Dictionary(rows.map{($0.tool,$0.title)},uniquingKeysWith:{a,_ in a})}
    private func change(_ action:(inout [String])->Void) {
        var next=keys;action(&next);pins=next.joined(separator:"|")
    }
    var body:some View {
        NavigationStack {
            List {
                let titles=names
                Section("Pinned") {
                    ForEach(keys,id:\.self){key in
                        HStack {
                            Button {change{$0.removeAll{$0==key}}} label:{Image(systemName:"minus.circle.fill").foregroundStyle(.red).frame(width:44,height:44)}
                                .buttonStyle(.borderless).accessibilityLabel("Unpin "+(titles[key] ?? key))
                            Text(titles[key] ?? key)
                        }
                    }.onMove{from,to in change{$0.move(fromOffsets:from,toOffset:to)}}
                }
                Section("Add tools") {
                    ForEach(titles.keys.filter{!keys.contains($0) && (query.isEmpty || (titles[$0] ?? $0).localizedCaseInsensitiveContains(query))}.sorted{titles[$0]!<titles[$1]!},id:\.self){key in
                        Button {change{$0.append(key)}} label:{Label(titles[key] ?? key,systemImage:"plus.circle.fill")}
                    }
                }
                Button("Restore default pins"){pins=ToolListing.pinned.joined(separator:"|")}
            }.environment(\.editMode,.constant(.active)).searchable(text:$query,prompt:"Find a tool to pin")
                .navigationTitle("Edit pinned tools").navigationBarTitleDisplayMode(.inline)
                .toolbar {ToolbarItem(placement:.confirmationAction){Button("Done"){dismiss()}}}
        }
    }
}
