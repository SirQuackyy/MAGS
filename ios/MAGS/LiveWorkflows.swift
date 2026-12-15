import SwiftUI

struct LiveNode: Codable, Identifiable {
    let id,title,role,status:String
    let deps:[String]
    let summary:String?
}
private struct LiveRun: Decodable, Identifiable {
    let id,title,state,source:String
    let stamp:Int64
    let nodes:[LiveNode]?
}
private struct LiveMessage: Decodable,Identifiable {
    let seq,stamp:Int64
    let key,role,kind,title,text,task:String
    var id:String { key }
}
private struct LivePage: Decodable {
    let runs:[LiveRun]
    let events:[LiveMessage]
}
private func feed(_ studio:Studio,_ scope:String,run:String?=nil,after:Int64=0) async throws -> LivePage {
    guard await studio.space?.scope==scope else { throw Issue.stale }
    var query:[String:Any]=["action":"live","after":after]
    if let run { query["run"]=run }
    let row=try await studio.client().repository(scope:scope,query:query)
    return try JSONDecoder().decode(LivePage.self,from:JSONSerialization.data(withJSONObject:row))
}

struct LiveWorkflows:View {
    @EnvironmentObject var studio:Studio
    @Environment(\.scenePhase) private var phase
    @State private var runs:[LiveRun]=[]
    @State private var note:String?
    @State private var loaded=false
    var body:some View {
        List {
            if let note { Text(note).foregroundStyle(.orange) }
            if loaded && runs.isEmpty { ContentUnavailableView("No activity yet",systemImage:"point.3.connected.trianglepath.dotted",description:Text("Start a Codex task or connect a desktop with workflows.")) }
            ForEach(runs){ run in
                NavigationLink { LiveRunView(initial:run) } label:{
                    VStack(alignment:.leading){
                        Text(run.title)
                        Text((run.source=="cloud" ? "Cloud":"Paired Mac")+" · "+run.state.capitalized).font(.caption)
                    }
                }
            }
        }.navigationTitle("Live workflows")
        .task(id:(studio.space?.scope ?? "")+String(phase == .active)){
            guard let scope=studio.space?.scope,phase == .active else { return }
            repeat {
                do {
                    let value=try await feed(studio,scope)
                    try Task.checkCancellation()
                    runs=value.runs;loaded=true;note=nil
                } catch { if !Task.isCancelled { note=error.localizedDescription } }
                try? await Task.sleep(for:.seconds(3))
            } while !Task.isCancelled
        }
    }
}
private struct LiveRunView:View {
    @EnvironmentObject var studio:Studio
    @Environment(\.scenePhase) private var phase
    let initial:LiveRun
    @State private var run:LiveRun?
    @State private var messages:[LiveMessage]=[]
    @State private var after:Int64=0
    @State private var selected:String?
    @State private var note:String?
    var body:some View {
        List {
            Section {
                Text((run ?? initial).state.capitalized)
                if let note { Text(note).foregroundStyle(.orange) }
            }
            if let nodes=run?.nodes,!nodes.isEmpty {
                Section("Task graph"){ TaskGraph(nodes:nodes,selection:$selected) }
                if let node=nodes.first(where:{$0.id==selected}) {
                    Section(node.title){
                        Text(node.role+" · "+node.status.capitalized)
                        if !node.deps.isEmpty { Text("Depends on "+node.deps.joined(separator:", ")) }
                        if let text=node.summary,!text.isEmpty { Text(text).textSelection(.enabled) }
                        Button("Show all agent output"){selected=nil}
                    }
                }
            }
            Section("Agent output and tool activity"){
                ForEach(messages.filter { selected==nil || $0.task==selected }.reversed()){ item in
                    VStack(alignment:.leading,spacing:4){
                        Text(item.role+" · "+Date(timeIntervalSince1970:Double(item.stamp)/1000).formatted(date:.omitted,time:.standard)).font(.caption).foregroundStyle(.secondary)
                        Text(item.title).font(.subheadline.bold())
                        if !item.text.isEmpty && item.text != item.title { Text(item.text).textSelection(.enabled) }
                    }
                }
            }
        }.navigationTitle((run ?? initial).title)
        .task(id:(studio.space?.scope ?? "")+initial.id+String(phase == .active)){
            guard let scope=studio.space?.scope,phase == .active else{return}
            repeat{
                var full=false
                do {
                    let page=try await feed(studio,scope,run:initial.id,after:after)
                    try Task.checkCancellation()
                    run=page.runs.first ?? run
                    if !page.events.isEmpty {
                        let keys=Set(page.events.map(\.key))
                        messages.removeAll{keys.contains($0.key)}
                        messages.append(contentsOf:page.events)
                        after=max(after,page.events.map(\.seq).max() ?? after)
                        full=page.events.count==100
                    }
                    note=nil
                } catch { if !Task.isCancelled{note=error.localizedDescription} }
                if !full {try? await Task.sleep(for:.seconds(2))}
            }while !Task.isCancelled
        }
    }
}

struct StoredTaskGraph: View {
    let nodes: [LiveNode]
    @State private var selection: String?
    var body: some View {
        Section("Task graph") {
            TaskGraph(nodes: nodes, selection: $selection)
            if let node = nodes.first(where: { $0.id == selection }) {
                Text(node.title).font(.headline)
                Text(node.role + " · " + node.status).font(.caption)
                if !node.deps.isEmpty { Text("Depends on " + node.deps.joined(separator: ", ")) }
                if let summary = node.summary, !summary.isEmpty { Text(summary).textSelection(.enabled) }
            }
        }
    }
}

struct TaskGraph:View {
    let nodes:[LiveNode]
    @Binding var selection:String?
    private func color(_ status:String)->Color {
        switch status {
        case "done","passed","completed":return .green
        case "failed","cancelled","blocked":return .orange
        case "running","in_progress":return .blue
        default:return .secondary
        }
    }
    private func nodeButton(_ node: LiveNode) -> some View {
        let border = RoundedRectangle(cornerRadius: 8)
        let line: CGFloat = selection == node.id ? 3 : 1
        let name = node.title + ", " + node.status
        let dependencies = node.deps.joined(separator: ", ")
        return Button(action: { selection = node.id }) {
            VStack(alignment: .leading, spacing: 2) {
                Text(node.title).font(.caption.bold()).lineLimit(2)
                Text(node.role + " · " + node.status).font(.caption2).lineLimit(1)
            }
            .frame(width: 172, height: 56, alignment: .leading)
            .padding(.horizontal, 8)
            .background(Color(uiColor: .systemBackground), in: border)
            .overlay(border.stroke(color(node.status), lineWidth: line))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(name))
        .accessibilityValue(Text(dependencies.isEmpty ? "" : "Depends on " + dependencies))
    }
    var body:some View {
        let ids=Set(nodes.map(\.id))
        var depth:[String:Int]=[:]
        for _ in 0..<nodes.count {
            let remaining=nodes.filter{depth[$0.id]==nil}
            if remaining.isEmpty{break}
            var changed=false
            for node in remaining where node.deps.filter(ids.contains).allSatisfy({depth[$0] != nil}){
                depth[node.id]=(node.deps.compactMap{depth[$0]}.max() ?? -1)+1;changed=true
            }
            if !changed{break}
        }
        let last=(depth.values.max() ?? 0)+1
        var rows:[Int:Int]=[:],positions:[String:CGPoint]=[:]
        for node in nodes {
            let column=depth[node.id] ?? last, row=rows[column,default:0]
            rows[column]=row+1;positions[node.id]=CGPoint(x:100+column*238,y:40+row*86)
        }
        let points=positions
        let h=CGFloat(max(1,rows.values.max() ?? 1)*86)
        return ScrollView([.horizontal,.vertical]){
            ZStack(alignment:.topLeading){
                Canvas { ctx,_ in
                    for node in nodes {
                        guard let to=points[node.id] else {continue}
                        for dep in node.deps{
                            guard let from=points[dep] else {continue}
                            let a=CGPoint(x:from.x+94,y:from.y),b=CGPoint(x:to.x-94,y:to.y)
                            var curve=Path();curve.move(to:a);curve.addCurve(to:b,control1:CGPoint(x:(a.x+b.x)/2,y:a.y),control2:CGPoint(x:(a.x+b.x)/2,y:b.y))
                            ctx.stroke(curve,with:.color(.secondary),lineWidth:1.5)
                            var arrow=Path();arrow.move(to:b);arrow.addLine(to:CGPoint(x:b.x-7,y:b.y-4));arrow.addLine(to:CGPoint(x:b.x-7,y:b.y+4));arrow.closeSubpath();ctx.fill(arrow,with:.color(.secondary))
                        }
                    }
                }
                ForEach(nodes){ node in
                    nodeButton(node)
                        .position(points[node.id] ?? CGPoint.zero)
                }
            }.frame(width:CGFloat((rows.keys.max() ?? 0)*238+202),height:h)
        }.frame(height:min(max(h,92),345))
    }
}

struct CodexComposer:View {
    @EnvironmentObject var studio:Studio
    @State private var feature=false
    @State private var prompt=""
    @State private var queued:Draft?
    @State private var confirm=false
    @State private var status:String?
    var body:some View {
        Form{
            Picker("Request",selection:$feature){Text("Project task").tag(false);Text("Feature workflow").tag(true)}.pickerStyle(.segmented)
            TextField(feature ? "Describe the feature and its acceptance criteria":"What should Codex do in this workspace?",text:$prompt,axis:.vertical).lineLimit(4...14)
            Button(feature ? "Review planning request":"Review cloud task"){
                do{
                    guard let space=studio.space,let profile=studio.profile else{throw Issue.stale}
                    queued=try ProjectTool(role:"studio",tool:"codex").draft(input:(feature ? "feature: ":"")+prompt,space:space,commit:profile.commit)
                    confirm=true
                }catch{status=error.localizedDescription}
            }.disabled(prompt.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
            .confirmationDialog("Queue Codex in "+studio.workspaceName+"? The worker can use tools and change files.",isPresented:$confirm,titleVisibility:.visible){
                Button("Queue cloud task"){if let job=queued{Task{do{try await studio.submitTask(job);prompt="";status=studio.snapshot.outbox.contains(where:{$0.id==job.id}) ? "Waiting for delivery in Sync.":"Submitted. Open Live workflows to follow Codex."}catch{status=error.localizedDescription}}}}
            }
            if let status{Text(status)}
            NavigationLink("Live workflows and agent output"){LiveWorkflows()}
        }.navigationTitle("Codex orchestrator")
    }
}
