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
                    LabeledContent("State",value:j.statusLabel)
                    LabeledContent("Workspace",value:s.jobWorkspace(j))
                    if let address=j.target {
                        LabeledContent("Role",value:address.discipline)
                        LabeledContent("Project checkpoint",value:String(address.revision))
                    }
                    if let date=j.submitted { LabeledContent("Submitted",value:date.formatted(date:.abbreviated,time:.shortened)) }
                    if j.plan==["project.run"] && !j.belongs(to:s.space?.scope) {
                        Label("Switch to the task’s original workspace before changing it.",systemImage:"folder.badge.questionmark")
                            .font(.footnote).foregroundStyle(.orange)
                    }
                    LabeledContent("Revision",value:String(j.revision))
                    Text(j.id).font(.caption.monospaced()).textSelection(.enabled)
                }
                if let message=j.guidance {
                    Section(j.recovery != nil ? "Worker files" : "Needs attention") {
                        Text(message).font(.callout)
                        if let r=j.recovery {
                            if let count=r.count { LabeledContent("Files published",value:String(count)) }
                            if r.pending && r.scope==s.space?.scope {
                                NavigationLink {
                                    RepositoryPanel(scope:r.scope,recoveryID:j.id)
                                } label: { Label("Review saved files",systemImage:"arrow.triangle.branch") }
                            } else if r.scope != s.space?.scope {
                                Text("Switch to the workspace used for this job to open its files.").font(.footnote).foregroundStyle(.secondary)
                            }
                            if let branch=r.branch {
                                Text(branch).font(.caption.monospaced()).textSelection(.enabled).foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                if j.mayCopy && j.belongs(to:s.space?.scope) {
                    Section {
                        NavigationLink { ReopenTask(job:j) } label: {
                            Label("Edit a copy",systemImage:"square.and.pencil")
                        }
                    } footer: {
                        Text("Start a new draft using these settings. Check existing files and provider charges before sending another task. Use Review for workflow decisions.")
                    }
                }
                Section("Steps"){
                    ForEach(Array(j.plan.enumerated()),id:\.offset){ n,step in
                        Label(step.replacingOccurrences(of:".",with:" ").capitalized,systemImage:n<j.index ? "checkmark.circle.fill" : n==j.index ? "arrow.right.circle" : "circle")
                            .foregroundStyle(n<=j.index ? Color.signal : Color.secondary)
                    }
                }
                Section("Artifacts"){
                    let ordered=j.artifacts
                    if ordered.count>1 {
                        Picker("Artifact",selection:$selected){
                            ForEach(ordered.indices,id:\.self){ n in
                                Text(ordered[n]==j.input ? "Input" : j.plan.first=="level.preview" && j.outputs.first==ordered[n] ? "Level layout" : n==0 ? "Latest result" : "Output \(n)").tag(n)
                            }
                        }
                    }
                    if let bytes,let verified,ordered.indices.contains(selected),ordered[selected]==verified {
                        JobOutputPanel(job:j,bytes:bytes).id(verified)
                        if j.plan.first=="level.preview" || j.plan.contains("dressing.preview") {
                            Payload(data:bytes)
                        }
                        Label(String(verified.prefix(20))+"…",systemImage:"checkmark.shield").font(.caption.monospaced()).foregroundStyle(Color.signal)
                        if verified != j.input,let store=s.savedResults {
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
                        if hash != j.input,let store=s.savedResults {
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
                if j.canCancel && j.belongs(to:s.space?.scope) {
                    Button("Cancel job",role:.destructive){ cancelling=true }
                        .confirmationDialog("Cancel this job?",isPresented:$cancelling,presenting:j){ shown in
                            Button("Cancel job",role:.destructive) { decide(shown,false) }
                        }
                }
                if let note=s.note { Text(note).foregroundStyle(.orange) }
            }
        }.navigationTitle(job?.title ?? "Job")
            .task(id:id) { if let job,job.target==nil { await s.identifyJobs([job]) } }
            .refreshable{ await s.sync() }
    }
    @ViewBuilder
    private func layoutAction(_ j:Job,_ bytes:Data,_ verified:String)->some View {
        if j.state=="done",j.plan.first=="mesh.block",verified==j.outputs.last,let space=s.space {
            Button("Save verified FBX to Art") { publishing=true }
                .disabled(posting)
                .confirmationDialog("Add this mesh to the shared Art folder?",isPresented:$publishing) {
                    Button("Publish checkpoint") {
                        guard !posting,job==j,self.verified==verified else { return }
                        posting=true
                        Task {
                            defer { posting=false }
                            do {
                                let updated=try await s.write(in:space) { try await $0.addBlock(bytes,job:j,in:space) }
                                posted="Available in checkpoint \(updated.head.revision)."
                            } catch { posted=error.localizedDescription }
                        }
                    }
                }
            if let posted { Text(posted).font(.footnote) }
        } else if j.state=="done",j.plan.first=="level.preview",verified==j.outputs.first,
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
                if let receipt=s.noteReceipt {
                    Label(receipt,systemImage:"checkmark.circle").foregroundStyle(Color.signal).font(.footnote)
                }
                if let issue=s.noteStorageError { Text(issue).foregroundStyle(.orange) }
                if !s.notes.isEmpty {
                    Section("On this device") {
                        ForEach(s.notes.filter { search.isEmpty || $0.path.localizedCaseInsensitiveContains(search) }) { item in
                            NavigationLink {
                                List {
                                    Section(item.path) {
                                        NoteEditor(path:item.path,original:item.original,text:item.text,previous:item)
                                    }
                                }.navigationTitle("Local note")
                            } label: {
                                VStack(alignment:.leading,spacing:4) {
                                    Text(item.path).lineLimit(2)
                                    if item.conflicts(with:s.space) {
                                        Label("Review changes",systemImage:"exclamationmark.triangle").foregroundStyle(.orange)
                                    } else if item.queued {
                                        Label("Waiting to sync",systemImage:"arrow.triangle.2.circlepath").foregroundStyle(Color.signal)
                                    } else {
                                        Label("Draft",systemImage:"pencil").foregroundStyle(.secondary)
                                    }
                                }
                            }
                        }
                    }
                }
                if let space=s.space {
                    NavigationLink { RepositoryPanel(scope:space.scope) } label: { Label("Repository, branches and commits",systemImage:"point.3.connected.trianglepath.dotted") }
                    Section("Checkpoint \(space.head.revision)"){
                        ForEach(space.visible.filter { entry in (search.isEmpty || entry.path.localizedCaseInsensitiveContains(search)) && !s.notes.contains(where:{$0.path==entry.path}) }){ entry in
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
    @State private var note:String?
    @State private var attempt=0
    var body:some View {
        List {
            Section("Checkpoint \(space.head.revision)"){
                Text(entry.path).font(.caption.monospaced()).textSelection(.enabled)
                if SceneInspection.scenePath(entry.path),entry.blob != nil {
                    NavigationLink {
                        WorkerToolLibrary(initial:"unity_live_eval",scene:SceneTaskInput(scope:space.scope,entry:entry))
                    } label: {Label("Inspect scene in Unity",systemImage:"checklist")}
                }
                if let data=content {
                    if entry.editable,let original=entry.blob?.h,data.count<=262144,let text=String(data:data,encoding:.utf8) {
                        NoteEditor(path:entry.path,original:original,text:text,previous:nil)
                    } else { Payload(data:data) }
                } else if let note {
                    Text(note).foregroundStyle(.orange)
                    Button("Retry download"){ attempt &+= 1 }
                } else { ProgressView("Checking file…") }
            }
        }.navigationTitle((entry.path as NSString).lastPathComponent)
        .task(id:attempt) {
            do {
                guard content==nil else {return}
                note=nil
                let data=try await s.client().contents(entry,in:space)
                try Task.checkCancellation()
                content=data
            } catch { if !Task.isCancelled { note=error.localizedDescription } }
        }
    }
}

struct NoteEditor:View {
    @EnvironmentObject var s:Studio
    @Environment(\.dismiss) var dismiss
    let path:String
    let previous:WorkspaceNote?
    @State private var text:String
    @State private var original:String
    @State private var error:String?
    @State private var removing=false
    @State private var fetching=false
    @State private var comparison:String?
    @State private var comparedHash:String?

    init(path:String,original:String,text:String,previous:WorkspaceNote?) {
        self.path=path
        self.previous=previous
        _original=State(initialValue:original)
        _text=State(initialValue:text)
    }
    private var current:Entry? { s.space?.visible.first { $0.path==path } }
    private var changed:Bool { s.space != nil && current?.blob?.h != original }
    private var locked:Bool {
        if let previous,s.sendingNote==previous.id { return true }
        return s.notes.first(where:{$0.path==path}) != previous || s.noteStorageError != nil
    }
    var body:some View {
        if locked {
            if let issue=s.noteStorageError { Text(issue).foregroundStyle(.orange) }
            else if let previous,s.sendingNote==previous.id { ProgressView("Syncing note…") }
            else { Text("This draft changed. Reopen it from Files before saving. You can still copy your text.").foregroundStyle(.orange) }
        }
        if previous?.queued==true {
            Text("Pause sync before editing this queued copy.").font(.footnote).foregroundStyle(.secondary)
            Text(text.isEmpty ? "(Empty file)" : text).textSelection(.enabled)
            Button("Pause sync and keep draft"){ save(queued:false) }.disabled(locked)
        } else {
            TextEditor(text:$text).frame(minHeight:225).accessibilityLabel("Note text")
        }
        Text("\(text.utf8.count) / 262144 bytes").font(.caption.monospacedDigit()).foregroundStyle(.secondary)
        if previous?.queued != true {
            if changed { comparisonView }
            Button("Save and sync") { save(queued:true) }
                .disabled(locked || changed || text.utf8.count>262144)
            Button("Keep draft on device") { save(queued:false) }
                .disabled(locked || text.utf8.count>262144)
        }
        Text("Save and sync keeps a copy here until the workspace confirms it. Drafts stay on this device until you choose to sync.").font(.footnote).foregroundStyle(.secondary)
        if let previous {
            Button("Discard local copy",role:.destructive){ removing=true }
                .disabled(locked)
                .confirmationDialog("Discard this copy and stop retrying?",isPresented:$removing,titleVisibility:.visible) {
                    Button("Discard local copy",role:.destructive) {
                        do { try s.discard(previous);dismiss() } catch { self.error=error.localizedDescription }
                    }
                } message: { Text("This leaves any changes already received by the workspace in place.") }
        }
        ShareLink(item:text)
        if let error { Text(error).foregroundStyle(.orange) }
    }
    @ViewBuilder private var comparisonView:some View {
        if let space=s.space,let entry=current,let blob=entry.blob,blob.size<=262144 {
            Label("Workspace note changed",systemImage:"exclamationmark.triangle").foregroundStyle(.orange)
            if let comparison,comparedHash==blob.h {
                Text("Workspace copy").font(.headline)
                Text(comparison.isEmpty ? "(Empty file)" : comparison).textSelection(.enabled)
                Text("Merge the text you want into your draft above. Use this version as the starting point, then save to replace it.").font(.footnote)
                Button("Use reviewed version as base") { original=blob.h;error=nil }
            } else {
                Button(fetching ? "Loading…" : "Compare workspace copy") {
                    fetching=true
                    Task {
                        defer { fetching=false }
                        do {
                            let bytes=try await s.client().contents(entry,in:space)
                            guard let remote=String(data:bytes,encoding:.utf8) else { throw Issue.invalid }
                            comparison=remote
                            comparedHash=blob.h
                            error=nil
                        } catch { self.error=error.localizedDescription }
                    }
                }.disabled(fetching)
            }
        } else {
            Text("The workspace copy was removed or is too large to edit. Keep your draft here or share it.").foregroundStyle(.orange)
        }
    }
    private func save(queued:Bool) {
        do {
            let item=try WorkspaceNote(path:path,original:original,text:text,queued:queued)
            try s.keep(item,replacing:previous)
            dismiss()
            if queued { Task { await s.sync() } }
        } catch { self.error=error.localizedDescription }
    }
}
