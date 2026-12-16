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
                        StageLabel(title:"Cloud tools")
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
        }.navigationTitle("Studio panels")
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
        }.id(current.id).navigationTitle(current.title).navigationBarTitleDisplayMode(.inline)
    }
    @ViewBuilder private var shortcuts:some View {
        switch current.id {
        case "workflows","blueprint","devlog":NavigationLink("Open workflows"){WorkflowBoard()}
        case "backlog","pitches":NavigationLink("Open backlog"){WorkflowBoard(initial:.backlog)}
        case "activity":NavigationLink("Inspect live workflows"){LiveWorkflows()}
        case "review","agent-review":NavigationLink("Review and approve"){ReviewCenter()}
        case "devices":NavigationLink("Paired desktops"){List{DesktopControlSection(reviewsOnly:false)}.navigationTitle("Devices")}
        case "workspace","checkpoints":NavigationLink("Browse repository"){RepositoryPanel(scope:scope)}
        case "forge":NavigationLink("Browse the shared library"){ProjectLibrary()}
        case "usage","performance","release","jam","crashes":NavigationLink("Project reports"){ProjectReports()}
        case "levels","sketch-level":NavigationLink("Open level generator"){LevelLab()}
        case "settings","setup":NavigationLink("Account and settings"){Account()}
        case "tools":NavigationLink("Tool directory"){WorkerToolLibrary()}
        case "chat","home":Button("Open composer"){editor.compose(plan:false)}.disabled(editor.sending)
        default:NavigationLink("View jobs and outputs"){Board()}
        }
        if current.id != "workflows" {
            Button("Plan a workflow"){editor.compose(plan:true)}.disabled(editor.sending)
        }
    }
    @ViewBuilder private func choices(_ key:String)->some View {
        let choices=rows.filter{$0.tool==key}
        if choices.isEmpty {
            VStack(alignment:.leading,spacing:3) {
                Text(ToolListing.titles[key] ?? key.replacingOccurrences(of:"_",with:" ").capitalized)
                Text(directory==nil ? "Availability unknown" : "Not offered by this workspace").font(.caption).foregroundStyle(.secondary)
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
