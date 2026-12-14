import SwiftUI

struct Detail:View {
    @EnvironmentObject var s:Studio
    let id:String
    @State private var bytes:Data?
    @State private var verified:String?
    @State private var errorText:String?
    @State private var cancelling=false
    @State private var approving=false
    @State private var publishing=false
    @State private var posting=false
    @State private var posted:String?
    @State private var selected=0
    @State private var pinned=false
    @State private var retry=0
    @State private var storageError:String?
    private var job:Job? { s.snapshot.jobs[id] }
    var body:some View {
        List {
            if let j=job {
                Section {
                    LabeledContent("State",value:j.state.capitalized)
                    LabeledContent("Revision",value:String(j.revision))
                    Text(j.id).font(.caption.monospaced()).textSelection(.enabled)
                }
                Section("Steps"){
                    ForEach(Array(j.plan.enumerated()),id:\.offset){ n,step in
                        Label(step.replacingOccurrences(of:".",with:" ").capitalized,systemImage:n<j.index ? "checkmark.circle.fill" : n==j.index ? "arrow.right.circle" : "circle")
                            .foregroundStyle(n<=j.index ? Color.signal : Color.secondary)
                    }
                }
                Section("Review"){
                    let ordered=j.artifacts
                    if ordered.count>1 {
                        Picker("Artifact",selection:$selected){
                            ForEach(ordered.indices,id:\.self){ n in
                                Text(ordered[n]==j.input ? "Input" : j.plan.first=="level.preview" && j.outputs.first==ordered[n] ? "Level layout" : n==0 ? "Latest result" : "Output \(n)").tag(n)
                            }
                        }
                    }
                    if let bytes,let verified,ordered.indices.contains(selected),ordered[selected]==verified {
                        Payload(data:bytes)
                        Label(String(verified.prefix(20))+"…",systemImage:"checkmark.shield").font(.caption.monospaced()).foregroundStyle(Color.signal)
                        if j.outputs.contains(verified),let store=s.savedResults {
                            Button(pinned ? "Remove offline copy" : "Save for offline review") {
                                do {
                                    if pinned { try store.remove(verified) }
                                    else { try store.pin(bytes,as:verified) }
                                    pinned.toggle()
                                    storageError=nil
                                } catch { storageError=error.localizedDescription }
                            }
                            if let storageError { Text(storageError).foregroundStyle(.orange) }
                        }
                        layoutAction(j,bytes,verified)
                        if j.canApprove && verified==j.artifact {
                            Button("Approve this result"){ approving=true }
                                .disabled(s.snapshot.outbox.contains{$0.command.job==j.id})
                                .confirmationDialog("Approve this revision?",isPresented:$approving,presenting:j){ shown in
                                    Button("Approve revision \(shown.revision)") { decide(shown,true) }
                                }
                        }
                    } else if let errorText {
                        Text(errorText).foregroundStyle(.orange)
                        Button("Retry download"){ retry &+= 1 }
                    }
                    else { ProgressView("Checking the result…") }
                }.task(id:"\(j.revision)-\(selected)-\(retry)-\(s.savedVersion)") {
                    verified=nil;bytes=nil;errorText=nil;posted=nil
                    pinned=false;storageError=nil
                    let ordered=j.artifacts
                    guard ordered.indices.contains(selected) else { selected=0;return }
                    let hash=ordered[selected]
                    do {
                        if j.outputs.contains(hash),let store=s.savedResults {
                            do {
                                if let local=try store.read(hash) {
                                    try Task.checkCancellation()
                                    bytes=local;verified=hash;pinned=true
                                    return
                                }
                            } catch {
                                try Task.checkCancellation()
                                storageError="Couldn’t verify the offline copy. Save again to replace it."
                            }
                        }
                        let result=try await s.client().object(j.commit,hash)
                        try Task.checkCancellation()
                        bytes=result;verified=hash
                    } catch { if !Task.isCancelled { errorText=error.localizedDescription } }
                }
                if j.canCancel {
                    Button("Cancel job",role:.destructive){ cancelling=true }
                        .confirmationDialog("Cancel this job?",isPresented:$cancelling,presenting:j){ shown in
                            Button("Cancel job",role:.destructive) { decide(shown,false) }
                        }
                }
                if let note=s.note { Text(note).foregroundStyle(.orange) }
            }
        }.navigationTitle(job?.title ?? "Job").refreshable{ await s.sync() }
    }
    @ViewBuilder
    private func layoutAction(_ j:Job,_ bytes:Data,_ verified:String)->some View {
        if j.state=="done",j.plan.first=="level.preview",verified==j.outputs.first,
           let space=s.space,let map=try? JSONDecoder().decode(Floorplan.self,from:bytes),
           map.validation.ok,map.validation.goalReachable {
            Button("Add layout to project") { publishing=true }
                .disabled(posting)
                .confirmationDialog("Add this layout to Assets/_Project/Levels in \(s.workspaceName)?",isPresented:$publishing) {
                    Button("Publish checkpoint") {
                        guard !posting,job==j,self.verified==verified else { return }
                        posting=true
                        Task {
                            defer {posting=false}
                            do {
                                let updated=try await s.write(in:space) { try await $0.addLayout(bytes,in:space) }
                                posted="Available in checkpoint \(updated.head.revision)."
                            } catch { posted=error.localizedDescription }
                        }
                    }
                }
            if let posted { Text(posted).font(.footnote) }
        }
    }
    func decide(_ displayed:Job,_ approve:Bool){
        guard job==displayed, let item=try? Draft.decision(displayed,approve:approve,displayed:verified)
        else { s.note=Issue.stale.localizedDescription;return }
        Task { await s.queue(item) }
    }
}
struct Payload:View {
    let data:Data
    var body:some View {
        if let object=try? JSONSerialization.jsonObject(with:data) as? [String:Any],
           let grid=object["grid"] as? [String],!grid.isEmpty,grid.count<=128,grid.allSatisfy({$0.count<=128}) {
            Canvas { context,size in
                let w=size.width/CGFloat(max(1,grid.map(\.count).max() ?? 1))
                let h=size.height/CGFloat(grid.count)
                for (y,row) in grid.enumerated() {
                    for (x,c) in row.enumerated() where c != " " {
                        let tile=CGRect(x:CGFloat(x)*w,y:CGFloat(y)*h,width:w+0.15,height:h+0.15)
                        context.fill(Path(tile),with:.color(c=="#" ? .panel : .signal))
                    }
                }
            }.frame(height:210).background(Color.ink).clipShape(RoundedRectangle(cornerRadius:12))
            Text("\(grid.count) rows · \((object["rooms"] as? [Any])?.count ?? 0) rooms").font(.caption)
        }
        if data.count<=2097152,let map=try? JSONDecoder().decode(Floorplan.self,from:data),
           map.validation.ok,map.validation.goalReachable {
            PlaytestLink(map:map)
        }
        if let image=UIImage(data:data) {
            Image(uiImage:image).resizable().scaledToFit()
        } else if let text=String(data:data.prefix(32768),encoding:.utf8) {
            ScrollView([.vertical,.horizontal]){ Text(text).font(.system(.caption,design:.monospaced)).textSelection(.enabled) }
                .frame(maxHeight:260)
            if data.count>32768 { Text("Showing the first 32 KB").font(.caption) }
        } else {
            Label(ByteCountFormatter.string(fromByteCount:Int64(data.count),countStyle:.file),systemImage:"doc")
        }
        ShareLink(item:data,preview:SharePreview("MAGS output"))
    }
}
struct Files:View {
    @EnvironmentObject var s:Studio
    @State private var search=""
    var body:some View {
        NavigationStack {
            List {
                if let space=s.space {
                    Section("Checkpoint \(space.head.revision)"){
                        ForEach(space.visible.filter {search.isEmpty || $0.path.localizedCaseInsensitiveContains(search)}){ entry in
                            NavigationLink { FileDetail(space:space,entry:entry) } label:{
                                Label {
                                    VStack(alignment:.leading,spacing:6){
                                        Text((entry.path as NSString).lastPathComponent).lineLimit(1)
                                        Text((entry.path as NSString).deletingLastPathComponent).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                                    }
                                } icon:{ Image(systemName:entry.editable ? "doc.text" : "doc").foregroundStyle(Color.signal) }
                            }
                        }
                    }
                    if space.visible.isEmpty { ContentUnavailableView("No files yet",systemImage:"folder",description:Text("Sync this workspace once from Studio.")) }
                } else if let note=s.note { Text(note).foregroundStyle(.orange) }
                else { ProgressView("Getting the latest checkpoint…") }
            }.navigationTitle("Files").searchable(text:$search).refreshable{ await s.sync() }
        }
    }
}
struct FileDetail:View {
    @EnvironmentObject var s:Studio
    let space:Workspace
    let entry:Entry
    @State private var content:Data?
    @State private var edit:String?
    @State private var note:String?
    @State private var saving=false
    @State private var saved=false
    @State private var base:Workspace?
    var body:some View {
        List {
            Section("Checkpoint \((base ?? space).head.revision)"){
                Text(entry.path).font(.caption.monospaced()).textSelection(.enabled)
                if let data=content {
                    if let draft=edit {
                        TextEditor(text:Binding(get:{edit ?? ""},set:{edit=$0;saved=false;note=nil})).frame(minHeight:250).disabled(saving)
                        Button(saved ? "Saved" : "Save to workspace") {
                            saving=true
                            Task {
                                defer {saving=false}
                                do {
                                    guard let base,let original=base.visible.first(where:{$0.path==entry.path}),
                                          s.space?.scope==base.scope else {throw Issue.conflict}
                                    let updated=try await s.write(in:base) { try await $0.saveNote(draft,entry:original,in:base) }
                                    self.base=updated
                                    content=Data(draft.utf8)
                                    saved=true;note="Saved in checkpoint \(updated.head.revision)."
                                } catch {note=error.localizedDescription}
                            }
                        }.disabled(saving || saved || Data(draft.utf8)==data)
                        ShareLink(item:draft)
                    } else { Payload(data:data) }
                } else if note==nil { ProgressView("Checking file…") }
                if let note { Text(note).foregroundStyle(saved ? Color.signal : Color.orange) }
            }
        }.navigationTitle((entry.path as NSString).lastPathComponent)
        .task {
            do {
                guard content==nil else {return}
                let data=try await s.client().contents(entry,in:space)
                base=space
                content=data
                if entry.editable && data.count<=262144 { edit=String(data:data,encoding:.utf8) }
            } catch { note=error.localizedDescription }
        }
    }
}
