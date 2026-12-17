import SwiftUI
import ImageIO

extension Color {
    private static func adaptive(_ light:UInt32,_ dark:UInt32) -> Color {
        Color(uiColor:UIColor { traits in
            let rgb = traits.userInterfaceStyle == .dark ? dark : light
            return UIColor(red:CGFloat((rgb>>16)&255)/255,green:CGFloat((rgb>>8)&255)/255,
                           blue:CGFloat(rgb&255)/255,alpha:1)
        })
    }
    static let ink = adaptive(0xFFFFFF,0x101113)
    static let panel = adaptive(0xF0F1F5,0x292A2D)
    static let chrome = adaptive(0xFFFFFF,0x101113)
    static let edge = adaptive(0xDBDDE4,0x44464A)
    static let blueAction = adaptive(0x064CDE,0xFFCA36)
    static let actionText = adaptive(0xFFFFFF,0x101113)
    static let linkBlue = adaptive(0x024CDD,0xFFD047)
    static let signal = adaptive(0x197533,0x73DE83)
    static let quiet = adaptive(0x565A66,0xBFBFC6)
    static let caution = adaptive(0xA03C09,0xFFB163)
}

enum EditorTab: String, CaseIterable, Identifiable {
    case review = "Inbox", workflows = "Runs", tools = "Tools", files = "Files"
    var id: Self { self }
    var symbol: String {
        switch self {
        case .workflows: return "point.3.connected.trianglepath.dotted"
        case .review: return "tray"
        case .tools: return "wrench"
        case .files: return "folder"
        }
    }
}

enum EditorSheet: String, Identifiable {
    case customize, newWork, requests, search, accounts, repository, alerts, projects, backlog, jobs, desktops, library, reports, live
    var id: Self { self }
}

@MainActor final class EditorSession: ObservableObject {
    @Published var tab = EditorTab(rawValue:UserDefaults.standard.string(forKey:PhoneView.start) ?? "") ?? .review
    @Published var runsReset=UUID()
    @Published var sheet: EditorSheet?
    @Published var branch: String?
    @Published var draft = "" { didSet { if oldValue != draft { edited() } } }
    @Published var attachment: Entry? { didSet { if oldValue != attachment { edited() } } }
    @Published var feed: String? { didSet { if oldValue != feed { edited() } } }
    @Published var planning = true { didSet { if oldValue != planning { edited() } } }
    @Published var composing = false
    @Published var agentPage = 0
    @Published var sending = false
    @Published var receipt: DesktopDevice.Receipt?
    @Published var receiptFeed: String?
    @Published var lastPrompt: String?
    @Published var lastID: String?
    @Published var deliveryError: String?
    var macTicket = UUID()
    // A retry of an unchanged brief keeps its receipt ID. Context may change
    // from Files while the original Agent view is off screen.
    private func edited() { macTicket = UUID(); deliveryError = nil }
    func compose(file: Entry? = nil, plan: Bool? = nil) {
        guard !sending else { return }
        if let file { attachment = file }
        if let plan { planning = plan }
        if plan == false { feed = nil }
        agentPage = 0
        sheet = .newWork
        composing = true
    }
}

struct StudioMark: View {
    var size: CGFloat = 27
    var body: some View {
        Image("CompanionMark").resizable().scaledToFit().frame(width:size,height:size*1.1).accessibilityHidden(true)
    }
}

struct EditorButton: ButtonStyle {
    var primary = false
    @Environment(\.isEnabled) private var enabled
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.font(.body.weight(.semibold))
            .foregroundStyle(primary ? Color.actionText : .primary).padding(.horizontal,12).padding(.vertical,6)
            .frame(maxWidth:.infinity,minHeight:48)
            .background(primary ? Color.blueAction : Color.panel, in:RoundedRectangle(cornerRadius:8))
            .overlay(RoundedRectangle(cornerRadius:8).stroke(primary ? Color.clear : .edge))
            .opacity(enabled ? (configuration.isPressed ? 0.72 : 1) : 0.45)
    }
}

struct EditorStrip: View {
    let labels: [String]
    @Binding var index: Int
    @Environment(\.dynamicTypeSize) private var typeSize
    var body: some View {
        if typeSize.isAccessibilitySize {
            ScrollViewReader { proxy in
                ScrollView(.horizontal,showsIndicators:true) {
                    choices.fixedSize(horizontal:true,vertical:false)
                }
                .onAppear { proxy.scrollTo(index,anchor:.center) }
                .onChange(of:index) { _,next in proxy.scrollTo(next,anchor:.center) }
            }
        } else { choices }
    }
    private var choices: some View {
        HStack(spacing:0) {
            ForEach(labels.indices,id:\.self) { i in
                Button { index = i } label: {
                    Text(labels[i]).font(.subheadline.weight(index == i ? .semibold : .regular))
                        .lineLimit(2).minimumScaleFactor(0.86).multilineTextAlignment(.center)
                        .padding(.horizontal,typeSize.isAccessibilitySize ? 14:2)
                        .foregroundStyle(index == i ? Color.primary : .quiet)
                        .frame(maxWidth:.infinity,minHeight:44)
                        .overlay(alignment:.bottom) {
                            if index == i { Color.linkBlue.frame(height:3) }
                        }
                }.id(i).buttonStyle(.plain).accessibilityAddTraits(i == index ? .isSelected : [])
            }
        }.background(Color.chrome)
    }
}

struct EditorHeader: View {
    @EnvironmentObject var s: Studio
    @EnvironmentObject var editor: EditorSession
    var body: some View {
        HStack(spacing:6) {
            ProjectSwitcherLabel()
            Spacer(minLength:0)
            Button { editor.sheet = .search } label: {
                Image(systemName:"magnifyingglass").font(.title2).frame(width:44,height:44)
            }.accessibilityLabel("Search project")
            ProjectMenu()
        }.buttonStyle(.plain).foregroundStyle(.primary)
            .padding(.leading,20).padding(.trailing,12).padding(.vertical,2)
            .background(Color.chrome)
            .task(id:s.space?.scope) { await refreshBranch() }
            .onChange(of:editor.sheet) { old, next in
                if old == .repository && next == nil { Task { await refreshBranch() } }
            }
    }
    private func refreshBranch() async {
        guard let scope=s.space?.scope else { return }
        do {
            let info=try await s.client().repository(scope:scope,query:["action":"info"])
            guard !Task.isCancelled,scope==s.space?.scope else { return }
            editor.branch = info["branch"] as? String
        } catch { if !Task.isCancelled && scope==s.space?.scope { editor.branch=nil } }
    }
}

struct ProjectSwitcherLabel: View {
    @EnvironmentObject private var s:Studio
    @EnvironmentObject private var editor:EditorSession
    var compact = false
    var body:some View {
        Button {editor.sheet = .projects} label:{
            HStack(spacing:7) {
                if !compact {
                    if s.projectName.localizedCaseInsensitiveContains("heartjack") {
                        Image(systemName:"heart.fill").font(.title2)
                            .overlay {Image(systemName:"bolt.fill").font(.footnote).blendMode(.destinationOut)}
                            .compositingGroup()
                    } else { StudioMark(size:23) }
                }
                Text(s.projectName).font(.headline).lineLimit(1).truncationMode(.middle)
                Image(systemName:"chevron.down").font(.caption.bold())
            }.frame(minHeight:44).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityLabel("Switch project, \(s.projectName)")
    }
}

struct ProjectMenu:View {
    @EnvironmentObject private var s:Studio
    @EnvironmentObject private var editor:EditorSession
    private var trouble:Bool { s.note != nil || s.conflictID != nil || s.notes.contains { $0.conflicts(with:s.space) } }
    private func option(_ label:String,_ icon:String,_ route:EditorSheet)->some View {
        Button {editor.sheet=route} label:{Label(label,systemImage:icon)}
    }
    var body:some View {
        Menu {
            option("Connections","desktopcomputer",.desktops)
            option(trouble ? "Sync needs attention" : "Account & sync",trouble ? "exclamationmark.icloud":"icloud",.accounts)
            option("Repository & branches","arrow.triangle.branch",.repository)
            Divider()
            option("Requests & replies","bubble.left.and.bubble.right",.requests)
            option("Backlog","list.bullet",.backlog)
            option("Jobs & artifacts","square.stack.3d.up",.jobs)
            option("Project reports","doc.text",.reports)
            Divider()
            option("Customize","slider.horizontal.3",.customize)
            option("Notifications","bell",.alerts)
        } label:{
            Image(systemName:"ellipsis.circle").font(.title2).foregroundStyle(.primary).frame(width:44,height:44)
                .overlay(alignment:.topTrailing) {
                    if trouble || s.deviceError {Circle().fill(Color.caution).frame(width:9,height:9).padding(5)}
                }
        }.accessibilityLabel(trouble ? "Project options, sync needs attention":"Project options")
    }
}

struct EditorTabs: View {
    @EnvironmentObject var editor: EditorSession
    @EnvironmentObject var s: Studio
    @Environment(\.colorScheme) private var scheme
    var body:some View {
        HStack(spacing:0) {
            ForEach(EditorTab.allCases) { tab in
                let selected=editor.tab == tab
                Button { editor.tab = tab } label:{
                    VStack(spacing:4) {
                        Image(systemName:tab.symbol).symbolVariant(selected ? .fill : .none)
                            .font(.system(size:21,weight:.medium)).frame(height:24)
                            .overlay(alignment:.topTrailing) {
                                if tab == .workflows && s.runningTotal > 0 {
                                    Text(s.runningBadge)
                                        .font(.system(size:10,weight:.bold)).monospacedDigit()
                                        .foregroundStyle(Color.chrome).frame(minWidth:16,minHeight:16)
                                        .padding(.horizontal,1).background(s.confirmedDesktopCount==nil ? Color.orange:Color.signal,in:Capsule()).offset(x:13,y:-5)
                                }
                                if tab == .review && s.reviewSummary.phone > 0 && !selected {
                                    Text(s.reviewSummary.phone > 99 ? "99+" : String(s.reviewSummary.phone))
                                        .font(.system(size:10,weight:.bold)).monospacedDigit()
                                        .foregroundStyle(Color.actionText).frame(minWidth:16,minHeight:16)
                                        .padding(.horizontal,2).background(Color.blueAction,in:Capsule()).offset(x:13,y:-6)
                                }
                            }
                        Text(tab.rawValue).font(.caption.weight(selected ? .semibold:.medium)).lineLimit(1).minimumScaleFactor(0.82)
                    }.foregroundStyle(selected ? Color.linkBlue : .quiet)
                        .frame(maxWidth:.infinity,minHeight:54).contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityAddTraits(selected ? .isSelected : [])
                    .accessibilityValue(tab == .review ? "\(s.reviewSummary.phone) decisions ready" : tab == .workflows ? (s.confirmedDesktopCount.map{"\($0) desktop"} ?? "Desktop status pending")+" and \(s.cloudRunning) cloud running" : "")
                    .accessibilityIdentifier("editor.tab."+tab.rawValue)
            }
            Divider().frame(height:32).padding(.horizontal,6)
            Button { editor.compose() } label:{
                Image(systemName:"plus").font(.title2.weight(.medium))
                    .foregroundStyle(scheme == .dark ? Color.primary : Color.white)
                    .frame(width:40,height:40)
                    .background(scheme == .dark ? Color.clear : .blueAction,in:Circle())
                    .overlay { if scheme == .dark { Circle().stroke(Color.primary,lineWidth:1.6) } }
                    .frame(width:52,height:54).contentShape(Rectangle())
            }.accessibilityLabel("New work").accessibilityIdentifier("workspace.new").disabled(editor.sending)
        }.dynamicTypeSize(...DynamicTypeSize.xxxLarge)
            .padding(.leading,4).padding(.trailing,12).padding(.vertical,4)
            .background(Color.chrome).overlay(alignment:.top){ Divider() }
    }
}

struct EditorDestination: View {
    let route: EditorSheet
    @EnvironmentObject var s: Studio
    @Environment(\.dismiss) var dismiss
    var body: some View {
        if route == .projects { WorkspaceSwitcher() }
        else if route == .customize { CustomizePhone() }
        else {
            NavigationStack {
                Group {
                    switch route {
                    case .newWork: AgentHome(creating:true)
                    case .requests: AgentHome().navigationTitle("Requests")
                    case .search: WorkspaceSearch()
                    case .customize: EmptyView()
                    case .accounts: Account()
                    case .repository:
                        if let space=s.space { RepositoryPanel(scope:space.scope) }
                        else { ContentUnavailableView("Waiting for sync",systemImage:"icloud") }
                    case .alerts: NotificationPreferences()
                    case .backlog: BacklogView()
                    case .jobs: Board()
                    case .desktops: Connections()
                    case .library: ProjectLibrary()
                    case .reports: ProjectReports()
                    case .live: RunsHome()
                    case .projects: EmptyView()
                    }
                }.navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement:.cancellationAction) { Button(route == .newWork ? "Cancel" : "Close") { dismiss() } } }
            }
        }
    }
}

struct StageLabel: View {
    let title: String
    var tone: Color = .linkBlue
    var body: some View {
        HStack(spacing:5) {
            Circle().fill(tone).frame(width:6,height:6)
            Text(title).font(.caption.weight(.medium)).foregroundStyle(tone)
        }.accessibilityElement(children:.combine)
    }
}

struct ProjectThumbnail: View {
    let entry: Entry
    let base: Workspace
    var owningScope:String?=nil
    @EnvironmentObject private var studio: Studio
    @State private var thumbnail: UIImage?
    @AppStorage(PhoneView.previews) private var previews=true
    @Environment(\.colorScheme) private var scheme
    var body: some View {
        GeometryReader { geo in
            if previews && Self.mesh(entry) {
                MeshThumbnail(entry:entry,base:base,scope:owningScope ?? base.scope)
            } else if previews,let thumbnail {
                Image(uiImage:thumbnail).resizable().scaledToFill()
                    .frame(width:geo.size.width,height:geo.size.height).clipped()
            } else {
                Image(systemName:Self.symbol(entry.path)).font(.title2).foregroundStyle(Color.linkBlue)
                    .frame(width:geo.size.width,height:geo.size.height).background(Color.panel)
            }
        }.task(id:(entry.blob?.h ?? "")+String(previews)) {
            thumbnail=nil
            guard previews,Self.canLoad(entry),studio.space?.scope==(owningScope ?? base.scope) else {return}
            guard let bytes=try? await studio.client().contents(entry,in:base),!Task.isCancelled else {return}
            let preview=await Task.detached(priority:.utility) { () -> CGImage? in
                guard let src=CGImageSourceCreateWithData(bytes as CFData,nil) else {return nil}
                return CGImageSourceCreateThumbnailAtIndex(src,0,[
                    kCGImageSourceCreateThumbnailFromImageAlways:true,
                    kCGImageSourceCreateThumbnailWithTransform:true,
                    kCGImageSourceThumbnailMaxPixelSize:800
                ] as CFDictionary)
            }.value
            if !Task.isCancelled,let preview,studio.space?.scope==(owningScope ?? base.scope) {thumbnail=UIImage(cgImage:preview)}
        }.accessibilityHidden(true)
    }
    static func mesh(_ item:Entry)->Bool {
        (item.blob?.size ?? Int.max)<=16*1024*1024 && ["fbx","glb","gltf","obj","stl","ply","3ds","3mf","dae"].contains((item.path as NSString).pathExtension.lowercased())
    }
    static func canLoad(_ item:Entry)->Bool {
        (item.blob?.size ?? Int.max) <= 2_097_152 && symbol(item.path)=="photo"
    }
    static func symbol(_ path:String) -> String {
        switch (path as NSString).pathExtension.lowercased() {
        case "png","jpg","jpeg","webp","heic","gif": return "photo"
        case "cs","swift","js","rs","py","json","shader","uxml","uss": return "chevron.left.forwardslash.chevron.right"
        case "obj","fbx","glb","gltf","usdz","prefab","blend": return "cube"
        case "mp3","wav","ogg","aif","m4a","mid","midi": return "waveform"
        case "mp4","mov","webm": return "film"
        case "unity": return "square.3.layers.3d"
        default: return "doc.text"
        }
    }
}
struct Metric:View {
    let number:Int
    let title:String
    let accent:Color
    var body:some View {
        VStack(alignment:.leading){
            Text("\(number)").font(.system(.title,design:.rounded,weight:.bold)).foregroundStyle(accent)
            Text(title).font(.caption).foregroundStyle(.secondary)
        }
    }
}

extension WorkspaceWorkflow {
    func cover(in base:Workspace) -> Entry? {
        var hashes=[String:String]()
        for item in value.execution?.changes ?? [] {
            if let hash=item.after {hashes["_Staging/Workflows/"+id+"/"+item.path]=hash}
        }
        for file in value.standaloneAsset?.previews ?? [] {hashes[file.path]=file.hash}
        for review in value.execution?.reviews ?? [] {
            for file in review.previews + [review.asset] {hashes[file.path]=file.hash}
        }
        guard !hashes.isEmpty else {return nil}
        return base.manifest.files.first {entry in
            guard let hash=hashes[entry.path],hash==entry.blob?.h else {return false}
            return ProjectThumbnail.canLoad(entry)
        }
    }
}

struct CoverCaption:View {
    let entry:Entry
    var body:some View {
        Text((entry.path as NSString).lastPathComponent).lineLimit(1).truncationMode(.middle)
            .font(.caption2.weight(.medium)).foregroundStyle(.white).padding(6)
            .background(Color.black.opacity(0.68),in:RoundedRectangle(cornerRadius:5)).padding(8)
    }
}
