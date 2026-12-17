import SwiftUI
import UIKit

// Presentation settings are local to the phone. They never change the runner,
// provider or approval policy, including when a view is reset.
enum PhoneAppearance: String, CaseIterable {
    case studio = "Studio", system = "System", light = "Light", dark = "Dark"
    func style(inspecting: Bool) -> ColorScheme? {
        switch self {
        case .studio: return inspecting ? .dark : .light
        case .system: return nil
        case .light: return .light
        case .dark: return .dark
        }
    }
}

enum ListDensity: String, CaseIterable {
    case compact = "Compact", standard = "Standard", roomy = "Roomy"
    var spacing: CGFloat {
        switch self { case .compact: return 5; case .standard: return 11; case .roomy: return 18 }
    }
}

enum PhoneView {
    static let appearance = "phone.appearance"
    static let start = "phone.start"
    static let density = "phone.listDensity"
    static let previews = "phone.previews"
    static let expanded = "phone.expanded"
    static let grid = "phone.grid"
    static let graph = "phone.graph"
    static let wrap = "phone.wrap"
}

private struct InspectingWork:EnvironmentKey {
    static let defaultValue:(UUID,Bool)->Void={_,_ in}
}
extension EnvironmentValues {
    var focusInspector:(UUID,Bool)->Void {
        get {self[InspectingWork.self]}
        set {self[InspectingWork.self]=newValue}
    }
}
extension View {
    func workInspector() -> some View {
        modifier(InspectorStyle())
    }
}

private struct InspectorStyle: ViewModifier {
    @AppStorage(PhoneView.appearance) var appearance = PhoneAppearance.studio
    @Environment(\.colorScheme) var scheme
    @Environment(\.focusInspector) var focus
    @State private var id=UUID()
    func body(content: Content) -> some View {
        content
            .tint(Color.linkBlue)
            .environment(\.colorScheme, appearance.style(inspecting: true) ?? scheme)
            .onAppear{focus(id,true)}
            .onDisappear{focus(id,false)}
            .toolbarColorScheme(appearance.style(inspecting:true),for:.navigationBar)
    }
}

struct WorkspaceTitle<Actions: View>: View {
    let title: String
    @ViewBuilder var actions: () -> Actions
    var body: some View {
        HStack(alignment: .center) {
            Text(title).font(.largeTitle.bold()).foregroundStyle(.primary)
                .frame(maxWidth: .infinity, alignment: .leading)
            actions()
        }.padding(.bottom, 4)
    }
}

struct ViewOptionsButton: View {
    @EnvironmentObject var editor: EditorSession
    var body: some View {
        Button { editor.sheet = .customize } label: {
            Image(systemName: "slider.horizontal.3").font(.title2.weight(.medium))
                .frame(width: 44, height: 44)
        }.accessibilityLabel("Customize view").accessibilityIdentifier("workspace.customize")
    }
}

struct LookupField: View {
    let label: String
    @Binding var query: String
    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(Color.quiet)
            TextField(label, text: $query).textInputAutocapitalization(.never)
                .autocorrectionDisabled().submitLabel(.search).font(.body)
            if !query.isEmpty {
                Button { query = "" } label: {
                    Image(systemName: "xmark.circle.fill").frame(width: 44,height: 44)
                }.foregroundStyle(Color.quiet).accessibilityLabel("Clear search")
            }
        }.padding(.leading,12).padding(.trailing,query.isEmpty ? 12 : 0)
            .frame(minHeight:44).background(Color.panel,in:RoundedRectangle(cornerRadius:11))
    }
}

struct RunProgressLabel: View {
    let title: String
    let detail: String
    let progress: Double?
    var symbol = "desktopcomputer"
    var bars = false
    @AppStorage(PhoneView.density) private var density = ListDensity.standard

    var body: some View {
        HStack(spacing: 13) {
            if let progress, !bars {
                ZStack {
                    Circle().stroke(Color.edge, lineWidth: 3)
                    Circle().trim(from:0, to:min(1,max(0,progress)))
                        .stroke(Color.linkBlue,style:StrokeStyle(lineWidth:3,lineCap:.round))
                        .rotationEffect(.degrees(-90))
                }.frame(width:32,height:32).accessibilityHidden(true)
            } else {
                Image(systemName: symbol).font(.title3).frame(width:32).accessibilityHidden(true)
            }
            VStack(alignment: .leading,spacing: 4) {
                Text(title).font(.body.weight(.semibold)).foregroundStyle(.primary)
                    .multilineTextAlignment(.leading)
                Text(detail).font(.subheadline).foregroundStyle(Color.quiet).multilineTextAlignment(.leading)
                if bars, let progress {
                    ProgressView(value: min(1,max(0,progress))).tint(Color.linkBlue)
                        .padding(.top,4).accessibilityHidden(true)
                }
            }.frame(maxWidth:.infinity,alignment:.leading)
            Image(systemName:"chevron.right").font(.footnote.weight(.medium)).foregroundStyle(Color.quiet)
                .accessibilityHidden(true)
        }.padding(.vertical,density.spacing).frame(minHeight:44)
            .contentShape(Rectangle()).accessibilityElement(children:.combine)
    }
}

struct CustomizePhone: View {
    @Environment(\.dismiss) private var dismiss
    @AppStorage(PhoneView.start) private var start = EditorTab.review
    @AppStorage(PhoneView.appearance) private var appearance = PhoneAppearance.studio
    @AppStorage(PhoneView.density) private var density = ListDensity.standard
    @AppStorage(PhoneView.previews) private var previews = true
    @AppStorage(PhoneView.expanded) private var expanded = false
    @AppStorage(PhoneView.graph) private var graph = true
    @AppStorage(PhoneView.grid) private var grid = true
    @AppStorage(PhoneView.wrap) private var wrap = true
    @Environment(\.dynamicTypeSize) private var typeSize
    @EnvironmentObject private var studio: Studio
    private var densityPicker: some View {
        Picker("List density",selection:$density) {
            ForEach(ListDensity.allCases,id:\.self) { Text($0.rawValue) }
        }
    }
    private var example: some View {
        VStack(alignment:.leading, spacing:4) {
            Text("Preview").font(.subheadline).foregroundStyle(Color.quiet)
            if let item=studio.runningDesktops.first {
                DesktopRunLabel(item:item)
            } else {
                RunProgressLabel(title:"Example workflow",detail:"Studio Mac · 2 of 4 tasks",progress:0.5)
            }
        }.allowsHitTesting(false)
    }
    var body: some View {
        NavigationStack {
            List {
                Section {
                    Picker("Start in",selection:$start) {
                        ForEach(EditorTab.allCases) { tab in Text(tab.rawValue).tag(tab) }
                    }
                    Picker("Appearance",selection:$appearance) {
                        ForEach(PhoneAppearance.allCases,id:\.self) { Text($0.rawValue) }
                    }
                } header: {
                    Text("On this iPhone").textCase(nil)
                } footer: {
                    if appearance == .studio {
                        Text("Studio uses a light workspace and a dark inspector. System follows your iPhone throughout.")
                    }
                }
                Section {
                    if typeSize.isAccessibilitySize {
                        densityPicker
                    } else {
                        densityPicker.pickerStyle(.segmented).labelsHidden().listRowSeparator(.hidden)
                    }
                    example
                } header: {
                    Text("List density").font(.title2.bold()).foregroundStyle(.primary).textCase(nil)
                }
                Section {
                    Toggle("Show asset previews",isOn:$previews)
                    Toggle("Expand logs by default",isOn:$expanded)
                    Toggle("Start runs in graph view",isOn:$graph)
                    Toggle("Show files as a grid",isOn:$grid)
                    Toggle("Wrap code lines",isOn:$wrap)
                    NavigationLink { NotificationPreferences() } label: { Label("Notifications",systemImage:"bell") }
                } footer: {
                    Text("These choices won’t change how your Mac runs tasks.")
                }
                Button("Reset view settings") {
                    start = .review; appearance = .studio; density = .standard
                    previews = true; expanded = false; graph = true; grid = true; wrap = true
                }
            }.listStyle(.plain).navigationTitle("Customize").navigationBarTitleDisplayMode(.large)
                .toolbar { ToolbarItem(placement:.confirmationAction) { Button("Done") { dismiss() } } }
        }.preferredColorScheme(appearance.style(inspecting:false)).presentationDragIndicator(.visible)
    }
}

struct DesktopRunLabel: View {
    let item: DesktopProgress
    var bars = false
    @EnvironmentObject private var studio: Studio
    var body: some View {
        let device=studio.devices.first { $0.feed == item.feed }
        let title=studio.shortDeviceName(item.feed)
        let steps=item.row.nodes ?? []
        let done=steps.filter { ["done","completed","passed"].contains($0.status) }.count
        let fresh=device?.online == true && studio.confirmedDesktopCount != nil
        let status = item.row.state.replacingOccurrences(of:"-",with:" ").capitalized
        let active = item.running && fresh && item.row.state.lowercased() == "running"
        let description = active && !steps.isEmpty ? "\(done) of \(steps.count) tasks" :
            (item.running && !fresh ? "Last seen · \(status)" : status)
        RunProgressLabel(title:item.row.title,detail:title+" · "+description,
                         progress:active && !steps.isEmpty ? Double(done)/Double(steps.count) : nil,
                         symbol:device?.online == true ? "desktopcomputer" : "clock",bars:bars)
    }
}

extension Studio {
    func shortDeviceName(_ feed:String) -> String {
        guard let device=devices.first(where:{$0.feed==feed}),
              !devices.contains(where:{$0.feed != feed && $0.label==device.label}) else { return desktopName(feed) }
        return device.label
    }
}
