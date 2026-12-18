import SwiftUI

private struct IndexHead: Decodable {
    let state: String
    let revision, manifest: String?
    let number, at, parsed, reused: Int?
    let counts: [String:Int]?
}

private struct GraphPage: Decodable {
    let revision: String
    let total: Int
    let truncated: Bool
    let results: [[String]]
}

private extension AccountCloud {
    func graph<T: Decodable>(_ project: String, _ params: [String:Any], as: T.Type) async throws -> T {
        #if DEBUG && targetEnvironment(simulator)
        if SimulatorStudy.enabled {
            let response = SimulatorStudy.graph(params)
            return try JSONDecoder().decode(T.self,from:JSONSerialization.data(withJSONObject:response))
        }
        #endif
        guard let subject = owner, UUID(uuidString: project) != nil,
              workspace?.profile?.projectID == project else { throw Issue.account }
        let access = try await token()
        let data = try await Self.request("/projects/\(project)/engine/graph", token: access, method: "POST", body: params)
        guard owner == subject, workspace?.profile?.projectID == project else { throw Issue.account }
        return try JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: data))
    }
}

struct ProjectGraph: View {
    @EnvironmentObject private var cloud: AccountCloud
    @EnvironmentObject private var studio: Studio
    @State private var head: IndexHead?
    @State private var busy = false
    @State private var message: String?
    @State private var search = ""
    @State private var query = ""
    let project: String
    private var current: Bool {
        guard let digest = studio.space?.head.digest else { return false }
        return head?.manifest == digest
    }
    var body: some View {
        List {
            Section {
                if let head, let number = head.number, let counts = head.counts {
                    Label("Checkpoint \(number)", systemImage: current ? "checkmark.circle" : "clock")
                    if !current {
                        Text("This index and your open files use different checkpoints. Results below are for checkpoint \(number).")
                            .foregroundStyle(Color.caution)
                    }
                    LabeledContent("Files", value: (counts["files"] ?? 0).formatted())
                    LabeledContent("Relationships", value: (counts["edges"] ?? 0).formatted())
                    LabeledContent("C# symbols", value: (counts["symbols"] ?? 0).formatted())
                    if let at = head.at {
                        LabeledContent("Indexed", value: Date(timeIntervalSince1970: Double(at)).formatted(date:.abbreviated,time:.shortened))
                    }
                } else if !busy {
                    Text("Index this project to trace file dependencies and find references without opening Unity.")
                }
                if let message { Text(message).foregroundStyle(Color.caution) }
                if busy { ProgressView("Checking project index…") }
                Button(head?.number == nil ? "Index project" : "Update index") { Task { await load(refresh:true) } }
                    .disabled(busy || current)
            } header: { Text("Cloud project index") } footer: {
                Text("The index reads files already synced to this project. Inferred relationships are suggestions. Unity verification is separate.")
            }
            if let head, let revision = head.revision, let number = head.number {
                let source = GraphSource(project: project, revision: revision, number: number)
                Section("Explore") {
                    TextField("File, C# symbol or document heading",text:$search)
                        .textInputAutocapitalization(.never).autocorrectionDisabled().submitLabel(.search)
                        .onSubmit { query = search.trimmingCharacters(in:.whitespacesAndNewlines) }
                    Button("Search project") { query = search.trimmingCharacters(in:.whitespacesAndNewlines) }
                        .disabled(search.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
                    if !query.isEmpty {
                        GraphResults(source:source,operation:"search",term:query).id(query + revision)
                    }
                }
                Section("Reference checks") {
                    ForEach(["issues","unknown"],id:\.self) { key in
                        let title = key == "issues" ? "Structural issues" : "Needs more evidence"
                        NavigationLink {
                            List { GraphResults(source:source,operation:key,term:"") }
                                .navigationTitle(title).navigationBarTitleDisplayMode(.inline)
                        } label: {
                            LabeledContent(title,value:String(head.counts?[key] ?? 0))
                        }
                    }
                }
                NavigationLink("Unity comparisons") { EngineAccuracy(project: project) }
            }
        }
        .navigationTitle("Project graph").navigationBarTitleDisplayMode(.inline)
        .toolbar(.visible,for:.navigationBar)
        .task(id: project) { await load(refresh:false) }
        .refreshable { await load(refresh:false) }
        .onChange(of: cloud.owner) { _,_ in head = nil }
        .onChange(of: studio.profile?.projectID) { _,_ in head = nil }
    }

    @MainActor private func load(refresh: Bool) async {
        guard !busy else { return }
        busy = true
        message = nil
        defer { busy = false }
        do {
            if refresh { _ = try await cloud.graph(project,["op":"refresh"],as:IndexHead.self) }
            for attempt in 0..<(refresh ? 12 : 1) {
                if attempt > 0 { try await Task.sleep(for:.seconds(3)) }
                let value = try await cloud.graph(project,["op":"status"],as:IndexHead.self)
                try Task.checkCancellation()
                head = value
                if !refresh || current || (value.number ?? 0) > (studio.space?.head.revision ?? 0) { return }
            }
            message = "Indexing was requested. Pull down to check again."
        } catch is CancellationError {
        } catch { message = error.localizedDescription }
    }
}

private struct GraphSource {
    let project, revision: String
    let number: Int
}

private struct GraphResults: View {
    @EnvironmentObject private var cloud: AccountCloud
    let source: GraphSource
    let operation, term: String
    @State private var rows = [[String]]()
    @State private var total: Int?
    @State private var error: String?
    @State private var busy = false

    var body: some View {
        if total == nil && error == nil {
            ProgressView("Loading results…").task { if !busy { await fetch() } }
        }
        if let total {
            Text("\(total) \(total == 1 ? "result" : "results") · Checkpoint \(source.number)").font(.footnote).foregroundStyle(.secondary)
        }
        ForEach(rows.indices,id:\.self) { i in
            let row = rows[i]
            let path = operation == "search" ? row.last : (operation == "references" ? row.dropFirst().first : row.first)
            if let path {
                NavigationLink {
                    GraphFile(source:source,path:path)
                } label: {
                    VStack(alignment:.leading,spacing:4) {
                        Text(path.split(separator:"/").last.map(String.init) ?? path).font(.headline)
                        Text(path).font(.caption).foregroundStyle(.secondary)
                        if operation == "search", row.count > 2 { Text(row[1]).font(.subheadline) }
                        if operation == "issues" || operation == "unknown" {
                            Text(row.dropFirst().joined(separator:" · ")).font(.footnote).foregroundStyle(Color.caution)
                        } else if row.last == "inferred" {
                            Text("Inferred from a C# identifier").font(.footnote).foregroundStyle(.secondary)
                        } else if row.count == 4 {
                            Text(row[2] == "serialized" ? "Saved asset reference" : row[2].replacingOccurrences(of:"-",with:" ").capitalized)
                                .font(.footnote).foregroundStyle(.secondary)
                        }
                    }.padding(.vertical,3)
                }
            }
        }
        if let error { Text(error).foregroundStyle(Color.caution) }
        if busy && total != nil { ProgressView() }
        if error != nil || (total ?? 0) > rows.count {
            Button(error == nil ? "Show more" : "Try again") { Task { await fetch() } }.disabled(busy)
        }
    }

    @MainActor private func fetch() async {
        guard !busy else { return }
        busy = true
        error = nil
        defer { busy = false }
        do {
            let params: [String:Any] = ["op":operation,"term":term,"number":source.number,
                                        "revision":source.revision,"offset":rows.count,"limit":50]
            let page = try await cloud.graph(source.project,params,as:GraphPage.self)
            try Task.checkCancellation()
            guard page.revision == source.revision else { throw Issue.conflict }
            rows += page.results
            total = page.total
        } catch is CancellationError {
        } catch { self.error = error.localizedDescription }
    }
}

private struct GraphFile: View {
    let source: GraphSource
    let path: String
    @State private var operation = "usedBy"
    var body: some View {
        List {
            Text(path).font(.callout.monospaced()).textSelection(.enabled)
            if path.hasSuffix(".prefab") || path.hasSuffix(".unity") {
                NavigationLink("View saved hierarchy") { HierarchyBrowser(source:source,path:path) }
            }
            Picker("Trace",selection:$operation) {
                Text("Used by").tag("usedBy")
                Text("Uses").tag("references")
                Text("Impact").tag("impact")
            }.pickerStyle(.segmented)
            Section {
                GraphResults(source:source,operation:operation,term:path).id(operation)
            } footer: {
                Text(operation == "impact" ? "Includes indirect dependencies. An inferred link is a lead to investigate." : "Only direct relationships at this checkpoint are shown.")
            }
        }.navigationTitle("Dependencies").navigationBarTitleDisplayMode(.inline)
    }
}

private struct SavedHierarchy: Decodable {
    struct Component: Decodable { let type: String }
    struct Node: Decodable {
        let name, tag: String
        let active: Bool
        let layerIndex: Int
        let components: [Component]
        let children: [Node]
    }
    struct Tree: Decodable { let source: String; let roots: [Node] }
    let revision, state, origin: String
    let result: Tree?
    let reason: String?
    let verification: Bool
}

private struct HierarchyBrowser: View {
    @EnvironmentObject private var cloud: AccountCloud
    let source: GraphSource
    let path: String
    @State private var reply: SavedHierarchy?
    @State private var error: String?

    private func explanation(_ reason: String?) -> String {
        switch reason {
        case "prefab-inheritance": return "Unity needs to resolve a nested prefab or its overrides before you can inspect these objects."
        case "unresolved-script": return "A component’s script could not be identified from the saved files. Open this revision in Unity to resolve it."
        case "hierarchy-budget", "incomplete-hierarchy", "index-budget": return "The hierarchy is too large for a complete saved preview. Inspect it in Unity."
        case "asset-not-indexed": return "Update the project index to include the saved hierarchy."
        default: return "MAGS couldn’t resolve every object from the saved files. Inspect this asset in Unity."
        }
    }

    var body: some View {
        List {
            Section {
                if let tree = reply?.result {
                    ForEach(tree.roots.indices,id:\.self) { index in
                        ObjectLink(node:tree.roots[index],parentActive:true)
                    }
                } else if let reply {
                    Label("Unity needed",systemImage:"desktopcomputer")
                    Text(explanation(reply.reason))
                } else if let error {
                    Text(error)
                    Button("Try again") { Task { await load() } }
                } else { ProgressView("Reading saved objects…") }
            } header: {
                Text("Checkpoint \(source.number)")
            } footer: {
                Text("This shows objects saved in the project. Unsaved edits and objects created at runtime are only visible in Unity.")
            }
        }
        .navigationTitle("Saved hierarchy").navigationBarTitleDisplayMode(.inline)
        .task { await load() }
    }

    @MainActor private func load() async {
        error=nil
        do {
            let key = path.hasSuffix(".prefab") ? "prefabPath" : "scenePath"
            let args: [String:Any] = [key:path,"maxDepth":96]
            let request: [String:Any] = ["op":"inspect","tool":"unity_scene_graph","args":args,
                                         "revision":source.revision,"number":source.number]
            let result = try await cloud.graph(source.project,request,as:SavedHierarchy.self)
            try Task.checkCancellation()
            let expected = (key == "prefabPath" ? "prefab:" : "scene:") + path
            guard result.revision == source.revision, !result.verification,
                  (result.origin == "serialized-asset" && result.state == "available" && result.result?.source == expected)
                    || (result.state == "editor-required" && result.result == nil) else { throw Issue.conflict }
            reply=result
        } catch is CancellationError {
        } catch { self.error="Couldn’t load this checkpoint. Refresh the project index and try again." }
    }
}

private struct ObjectLink: View {
    let node: SavedHierarchy.Node
    let parentActive: Bool
    var body: some View {
        NavigationLink {
            List {
                LabeledContent("Active in hierarchy",value:parentActive && node.active ? "Yes" : "No")
                LabeledContent("Active on this object",value:node.active ? "Yes" : "No")
                LabeledContent("Tag",value:node.tag)
                LabeledContent("Layer",value:String(node.layerIndex))
                Section("Components") {
                    ForEach(node.components.indices,id:\.self) { i in Text(node.components[i].type) }
                }
                if !node.children.isEmpty {
                    Section("Children") {
                        ForEach(node.children.indices,id:\.self) { i in
                            ObjectLink(node:node.children[i],parentActive:parentActive && node.active)
                        }
                    }
                }
            }.navigationTitle(node.name).navigationBarTitleDisplayMode(.inline)
        } label: {
            VStack(alignment:.leading,spacing:4) {
                Label(node.name,systemImage:parentActive && node.active ? "cube" : "cube.transparent")
                Text("\(node.components.count) components · \(node.children.count) children")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
    }
}
