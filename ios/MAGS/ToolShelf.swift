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
            .task(id:studio.space?.scope){ if directory==nil {await load()} }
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
            rows=items;directory=data;message=items.isEmpty ? "No tools were returned for this account.":nil
        } catch {if !Task.isCancelled {message=error.localizedDescription}}
    }
}
