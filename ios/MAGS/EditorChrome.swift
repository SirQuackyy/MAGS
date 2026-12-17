import SwiftUI
import ImageIO

extension Color {
    static let ink = Color(red: 30/255, green: 33/255, blue: 42/255)
    static let panel = Color(red: 41/255, green: 45/255, blue: 56/255)
    static let chrome = Color(red: 24/255, green: 27/255, blue: 35/255)
    static let edge = Color(red: 56/255, green: 61/255, blue: 74/255)
    static let blueAction = Color(red: 41/255, green: 99/255, blue: 246/255)
    static let linkBlue = Color(red: 140/255, green: 181/255, blue: 1)
    static let signal = Color(red: 77/255, green: 219/255, blue: 150/255)
    static let quiet = Color(red: 174/255, green: 181/255, blue: 198/255)
}

enum EditorTab: String, CaseIterable, Identifiable {
    case agent = "Agent", workflows = "Workflows", review = "Review", tools = "Tools", files = "Files"
    var id: Self { self }
    var symbol: String {
        switch self {
        case .agent: return "sparkles"
        case .workflows: return "point.3.connected.trianglepath.dotted"
        case .review: return "checkmark.square"
        case .tools: return "wrench"
        case .files: return "folder"
        }
    }
}

enum EditorSheet: String, Identifiable {
    case accounts, repository, alerts, projects, backlog, jobs, desktops, library, reports, live
    var id: Self { self }
}

@MainActor final class EditorSession: ObservableObject {
    @Published var tab: EditorTab = .agent
    @Published var sheet: EditorSheet?
    @Published var branch: String?
    @Published var draft = "" { didSet { if oldValue != draft { edited() } } }
    @Published var attachment: Entry? { didSet { if oldValue != attachment { edited() } } }
    @Published var feed: String? { didSet { if oldValue != feed { edited() } } }
    @Published var planning = true { didSet { if oldValue != planning { edited() } } }
    @Published var composing = false
    @Published var agentRoot = UUID()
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
        tab = .agent
        agentPage = 0
        agentRoot = UUID()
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
        configuration.label.font(.subheadline.weight(.semibold))
            .foregroundStyle(.white).padding(.horizontal,10)
            .frame(maxWidth:.infinity,minHeight:44)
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
                    Text(labels[i]).font(.footnote.weight(index == i ? .semibold : .regular))
                        .lineLimit(2).minimumScaleFactor(0.86).multilineTextAlignment(.center)
                        .padding(.horizontal,typeSize.isAccessibilitySize ? 14:2)
                        .foregroundStyle(index == i ? Color.white : .quiet)
                        .frame(maxWidth:.infinity,minHeight:44)
                        .background(index == i ? Color.panel : .clear)
                        .overlay(alignment:.bottom) {
                            if index == i { Color.linkBlue.frame(height:2) }
                        }
                }.id(i).buttonStyle(.plain).accessibilityAddTraits(i == index ? .isSelected : [])
            }
        }.background(Color.chrome)
    }
}

struct EditorHeader: View {
    @EnvironmentObject var s: Studio
    @EnvironmentObject var editor: EditorSession
    @EnvironmentObject var alerts: PhoneAlerts
    private var trouble: Bool { s.note != nil || s.conflictID != nil || s.notes.contains { $0.conflicts(with:s.space) } }
    var body: some View {
        HStack(spacing:3) {
            Button { editor.sheet = .projects } label: {
                HStack(spacing:6) {
                    StudioMark()
                    Text(s.projectName).font(.headline).lineLimit(1).truncationMode(.middle)
                    Image(systemName:"chevron.down").font(.caption2)
                }.frame(maxWidth:.infinity,minHeight:44,alignment:.leading).contentShape(Rectangle())
            }.accessibilityLabel("Switch workspace, \(s.projectName)")
            Button { editor.sheet = .repository } label: {
                HStack(spacing:5) {
                    Image(systemName:"arrow.triangle.branch")
                    if let branch=editor.branch, !branch.hasPrefix("mags/snapshots/"), branch.count<=10 {
                        Text(branch).lineLimit(1).truncationMode(.middle)
                    }
                }.font(.caption.weight(.medium)).padding(.horizontal,9).padding(.vertical,7)
                    .background(Color.panel,in:RoundedRectangle(cornerRadius:7))
                    .frame(minWidth:44,maxWidth:70,minHeight:44,alignment:.trailing).contentShape(Rectangle())
            }.accessibilityLabel("Repository and branches, \(editor.branch ?? "open Git")")
            Button { editor.sheet = .desktops } label: {
                Image(systemName:"desktopcomputer").font(.title3).frame(width:44,height:44)
                    .overlay(alignment:.topTrailing) {
                        if s.deviceError {dot(.orange)}
                        else if s.deviceCheck != nil {dot(s.onlineFeeds.isEmpty ? .secondary : .signal)}
                    }
            }.accessibilityLabel("Computers, \(s.onlineFeeds.count) connected to this project")
            Button { editor.sheet = .accounts } label: {
                Image(systemName:trouble ? "exclamationmark.icloud" : s.syncing ? "arrow.triangle.2.circlepath.icloud" : "icloud")
                    .font(.title3).frame(width:44,height:44)
                    .overlay(alignment:.topTrailing) { dot(trouble ? .orange : s.last == nil ? .secondary : .signal) }
            }.accessibilityLabel(trouble ? "Sync needs attention" : "Workspace and sync")
            Button { editor.sheet = .alerts } label: {
                Image(systemName:"bell").font(.title3).frame(width:44,height:44)
                    .overlay(alignment:.topTrailing) { if s.reviewCount > 0 { dot(.orange) } }
            }.accessibilityLabel("Notifications, \(s.reviewCount) pending")
        }.buttonStyle(.plain).padding(.leading,14).padding(.trailing,5).padding(.vertical,4)
            .background(Color.chrome).overlay(alignment:.bottom) { Divider() }
            .task(id:s.space?.scope) { await refreshBranch() }
            .onChange(of:editor.sheet) { old, next in
                if old == .repository && next == nil { Task { await refreshBranch() } }
            }
    }
    private func dot(_ color:Color) -> some View {
        Circle().fill(color).frame(width:8,height:8).padding(6)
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

struct EditorTabs: View {
    @EnvironmentObject var editor: EditorSession
    @EnvironmentObject var s: Studio
    var body: some View {
        HStack(spacing:0) {
            ForEach(EditorTab.allCases) { tab in
                Button { editor.tab = tab } label: {
                    VStack(spacing:4) {
                        Image(systemName:tab.symbol).font(.system(size:19,weight:.medium)).frame(height:24)
                            .overlay(alignment:.topTrailing) {
                                if tab == .workflows && s.runningTotal > 0 {
                                    Text(s.runningBadge)
                                        .font(.system(size:10,weight:.bold)).monospacedDigit()
                                        .foregroundStyle(Color.chrome).frame(minWidth:16,minHeight:16)
                                        .padding(.horizontal,1).background(s.confirmedDesktopCount==nil ? Color.orange:Color.signal,in:Capsule()).offset(x:13,y:-5)
                                }
                                if tab == .review && s.reviewCount > 0 {
                                    Text(s.reviewCount > 99 ? "99+" : String(s.reviewCount))
                                        .font(.system(size:10,weight:.bold)).monospacedDigit()
                                        .foregroundStyle(Color.chrome).frame(minWidth:16,minHeight:16)
                                        .padding(.horizontal,1).background(.orange,in:Capsule()).offset(x:13,y:-5)
                                }
                            }
                        Text(tab.rawValue).font(.caption2.weight(.medium)).lineLimit(1).minimumScaleFactor(0.78)
                    }.foregroundStyle(editor.tab == tab ? Color.linkBlue : .quiet)
                        .frame(maxWidth:.infinity,minHeight:52).contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityAddTraits(editor.tab == tab ? .isSelected : [])
                    .accessibilityValue(tab == .review ? "\(s.reviewCount) pending" : tab == .workflows ? (s.confirmedDesktopCount.map{"\($0) desktop"} ?? "Desktop status pending")+" and \(s.cloudRunning) cloud running" : "")
                    .accessibilityIdentifier("editor.tab."+tab.rawValue)
            }
        }.padding(.top,5).padding(.bottom,2).background(Color.chrome)
            .overlay(alignment:.top) { Divider() }
    }
}

struct EditorDestination: View {
    let route: EditorSheet
    @EnvironmentObject var s: Studio
    @Environment(\.dismiss) var dismiss
    var body: some View {
        if route == .projects { WorkspaceSwitcher() }
        else {
            NavigationStack {
                Group {
                    switch route {
                    case .accounts: Account()
                    case .repository:
                        if let space=s.space { RepositoryPanel(scope:space.scope) }
                        else { ContentUnavailableView("Waiting for sync",systemImage:"icloud") }
                    case .alerts: NotificationPreferences()
                    case .backlog: WorkflowBoard(initial:.backlog)
                    case .jobs: Board()
                    case .desktops: List { DesktopControlSection(reviewsOnly:false) }.navigationTitle("Devices")
                    case .library: ProjectLibrary()
                    case .reports: ProjectReports()
                    case .live: LiveWorkflows()
                    case .projects: EmptyView()
                    }
                }.navigationBarTitleDisplayMode(.inline)
                .toolbar { ToolbarItem(placement:.cancellationAction) { Button("Close") { dismiss() } } }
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
    @EnvironmentObject private var studio: Studio
    @State private var thumbnail: UIImage?
    var body: some View {
        GeometryReader { geo in
            if let thumbnail {
                Image(uiImage:thumbnail).resizable().scaledToFill()
                    .frame(width:geo.size.width,height:geo.size.height).clipped()
            } else {
                Image(systemName:Self.symbol(entry.path)).font(.title2).foregroundStyle(Color.linkBlue)
                    .frame(width:geo.size.width,height:geo.size.height).background(Color.chrome)
            }
        }.task(id:entry.blob?.h) {
            thumbnail=nil
            guard Self.canLoad(entry),studio.space?.scope==base.scope else {return}
            guard let bytes=try? await studio.client().contents(entry,in:base),!Task.isCancelled else {return}
            let preview=await Task.detached(priority:.utility) { () -> CGImage? in
                guard let src=CGImageSourceCreateWithData(bytes as CFData,nil) else {return nil}
                return CGImageSourceCreateThumbnailAtIndex(src,0,[
                    kCGImageSourceCreateThumbnailFromImageAlways:true,
                    kCGImageSourceCreateThumbnailWithTransform:true,
                    kCGImageSourceThumbnailMaxPixelSize:800
                ] as CFDictionary)
            }.value
            if !Task.isCancelled,let preview,studio.space?.scope==base.scope {thumbnail=UIImage(cgImage:preview)}
        }.accessibilityHidden(true)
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
