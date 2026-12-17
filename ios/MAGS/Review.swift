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
                if j.mayTransfer && j.belongs(to:s.space?.scope) {
                    Section {NavigationLink {DesktopTransfer(job:j)} label:{Label("Send to desktop",systemImage:"desktopcomputer")}}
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
    @EnvironmentObject var editor:EditorSession
    @State private var search=""
    @State private var folder=""
    @State private var grid=true
    @State private var selected:Entry?
    private var listing:[Entry] {
        (s.space?.visible ?? []).filter { search.isEmpty ? $0.path.hasPrefix(folder) : $0.path.localizedCaseInsensitiveContains(search) }
    }
    private func folders(_ items:[Entry])->[String] {
        guard search.isEmpty else {return []}
        let names=items.compactMap { entry -> String? in
            let path=entry.path.dropFirst(folder.count)
            guard let i=path.firstIndex(of:"/") else { return nil }
            return String(path[..<i])
        }
        return Set(names).sorted { $0.localizedStandardCompare($1) == .orderedAscending }
    }
    private func direct(_ items:[Entry])->[Entry] {
        items.filter { !search.isEmpty || !$0.path.dropFirst(folder.count).contains("/") }
    }
    var body:some View {
        NavigationStack {
            VStack(spacing:0) {
                if let base=s.space {
                    HStack {
                        Text("Files").font(.title2.bold())
                        Spacer()
                        Button { grid.toggle() } label:{
                            Image(systemName:grid ? "list.bullet":"square.grid.2x2").frame(width:44,height:44)
                        }.accessibilityLabel(grid ? "List view":"Grid view")
                        NavigationLink {RepositoryPanel(scope:base.scope)} label: {
                            Label("Git",systemImage:"arrow.triangle.branch").font(.footnote.weight(.semibold)).frame(minHeight:44)
                        }
                    }.padding(.horizontal,15)
                    HStack(spacing:0) {
                        Button { folder="";search="";selected=nil } label:{
                            Text("Browse").frame(maxWidth:.infinity,minHeight:44).background(Color.panel)
                                .overlay(alignment:.bottom){Color.linkBlue.frame(height:2)}
                        }.buttonStyle(.plain)
                        forRepo("Changes","compare",base)
                        forRepo("History","history",base)
                        forRepo("Pull requests","prs",base)
                    }.font(.footnote.weight(.medium)).lineLimit(2).minimumScaleFactor(0.85).background(Color.chrome)
                    browser(base)
                    if let selected {
                        HStack(spacing:8) {
                            Text((selected.path as NSString).lastPathComponent).font(.caption).lineLimit(2).truncationMode(.middle)
                            Spacer()
                            NavigationLink { FileDetail(space:base,entry:selected) } label:{Text("Inspect").frame(minHeight:44)}
                            Button {editor.compose(file:selected)} label: {Label("Ask Codex",systemImage:"sparkles").padding(.horizontal,10).frame(minHeight:42).background(Color.blueAction,in:RoundedRectangle(cornerRadius:8)).foregroundStyle(.white)}
                                .disabled(editor.sending || !base.manifest.files.contains(selected))
                        }.font(.footnote).padding(.horizontal,13).padding(.vertical,8).background(Color.chrome)
                    }
                } else if let note=s.note {Text(note).foregroundStyle(.orange).padding();Button("Retry"){Task{await s.sync()}}}
                else { ProgressView("Getting the latest checkpoint…") }
            }.background(Color.ink).toolbar(.hidden,for:.navigationBar)
                .onChange(of:s.space?.head) {_,_ in
                    if let selected,s.space?.manifest.files.contains(selected) != true {self.selected=nil}
                }
        }
    }
    private func forRepo(_ title:String,_ destination:String,_ base:Workspace)->some View {
        NavigationLink {RepositoryPanel(scope:base.scope,initialView:destination)} label:{
            Text(title).multilineTextAlignment(.center).frame(maxWidth:.infinity,minHeight:44).contentShape(Rectangle())
        }.buttonStyle(.plain).foregroundStyle(Color.quiet)
    }
    private func browser(_ base:Workspace)->some View {
        let items=listing,entries=direct(items),dirs=folders(items)
        return ScrollView {
            LazyVStack(alignment:.leading,spacing:10) {
                HStack {
                    Image(systemName:"magnifyingglass").foregroundStyle(Color.quiet)
                    TextField("Find a file or folder…",text:$search).font(.body).autocorrectionDisabled().textInputAutocapitalization(.never)
                    if !search.isEmpty { Button {search=""} label:{ Image(systemName:"xmark.circle.fill").frame(width:44,height:44) }.accessibilityLabel("Clear search") }
                }.padding(.horizontal,12).frame(minHeight:44).background(Color.chrome,in:RoundedRectangle(cornerRadius:8))
                if let receipt=s.noteReceipt { Label(receipt,systemImage:"checkmark.circle").foregroundStyle(Color.signal).font(.footnote) }
                if let issue=s.noteStorageError { Text(issue).foregroundStyle(.orange) }
                drafts
                HStack {
                    if !folder.isEmpty && search.isEmpty {
                        Button {folder=(folder.dropLast() as Substring).lastIndex(of:"/").map{String(folder[...$0])} ?? "";selected=nil} label:{
                            Image(systemName:"chevron.left").frame(width:36,height:44)
                        }.accessibilityLabel("Parent folder")
                    }
                    Text(search.isEmpty ? (folder.isEmpty ? "Checkpoint \(base.head.revision)":folder) : "\(entries.count) matches").font(.footnote.weight(.medium)).lineLimit(2).truncationMode(.head)
                    Spacer()
                    NavigationLink { ProjectLibrary() } label:{Text("Library").font(.footnote).frame(minHeight:44)}
                }
                ForEach(dirs,id:\.self) { dir in
                    Button {folder+=dir+"/";selected=nil} label: {
                        HStack {
                            Image(systemName:"folder").foregroundStyle(Color.linkBlue)
                            Text(dir).font(.subheadline.weight(.medium)).foregroundStyle(.white)
                            Spacer()
                            Image(systemName:"chevron.right").font(.caption).foregroundStyle(Color.quiet)
                        }.frame(minHeight:44).contentShape(Rectangle())
                    }.buttonStyle(.plain)
                    Divider()
                }
                if grid && search.isEmpty {
                    LazyVGrid(columns:[GridItem(.adaptive(minimum:91),spacing:8)],spacing:8) {
                        ForEach(entries) { entry in
                            Button { selected=entry } label:{
                                VStack(spacing:4) {
                                    ProjectThumbnail(entry:entry,base:base).frame(height:75).clipShape(RoundedRectangle(cornerRadius:5))
                                    Text((entry.path as NSString).lastPathComponent).font(.caption).lineLimit(2).truncationMode(.middle).frame(height:33)
                                }.padding(5).background(selected==entry ? Color.blueAction.opacity(0.25):.panel)
                                .clipShape(RoundedRectangle(cornerRadius:8))
                                .overlay(RoundedRectangle(cornerRadius:8).stroke(selected==entry ? Color.linkBlue:.edge))
                            }.buttonStyle(.plain).accessibilityAddTraits(selected==entry ? .isSelected:[])
                        }
                    }
                } else {
                    ForEach(entries) { entry in
                        NavigationLink { FileDetail(space:base,entry:entry) } label:{
                            HStack {
                                Image(systemName:ProjectThumbnail.symbol(entry.path)).foregroundStyle(Color.linkBlue)
                                Text(search.isEmpty ? (entry.path as NSString).lastPathComponent : entry.path).lineLimit(3).truncationMode(.middle)
                                Spacer()
                                Image(systemName:"chevron.right").font(.caption)
                            }.frame(minHeight:44).contentShape(Rectangle())
                        }.buttonStyle(.plain)
                        Divider()
                    }
                }
                if dirs.isEmpty && entries.isEmpty {ContentUnavailableView(search.isEmpty ? "No files here" : "No matching files",systemImage:"folder",description:Text(search.isEmpty ? "Pull down to sync the latest project files." : "Try a filename or part of its path."))}
                NavigationLink {RepositoryPanel(scope:base.scope)} label:{Label("Repository, branches and commits",systemImage:"arrow.triangle.branch").frame(minHeight:44)}
            }.padding(.horizontal,15).padding(.vertical,10)
        }.refreshable {await s.sync()}.scrollDismissesKeyboard(.interactively)
            .onChange(of:search){_,_ in selected=nil}
            .id(folder)
    }
    @ViewBuilder private var drafts:some View {
        if !s.notes.isEmpty {
            Text("On this device").font(.headline)
            ForEach(s.notes.filter {search.isEmpty || $0.path.localizedCaseInsensitiveContains(search)}) { item in
                NavigationLink {
                    List { Section(item.path) {NoteEditor(path:item.path,original:item.original,text:item.text,previous:item)} }
                        .navigationTitle(item.conflicts(with:s.space) ? "Resolve conflict":"Local note").navigationBarTitleDisplayMode(.inline)
                } label: {
                    VStack(alignment:.leading,spacing:5) {
                        Text(item.path).lineLimit(2)
                        StageLabel(title:item.conflicts(with:s.space) ? "Review conflict" : item.queued ? "Waiting to sync" : "Local draft",tone:item.conflicts(with:s.space) ? .orange:.linkBlue)
                    }.frame(maxWidth:.infinity,alignment:.leading).padding(12).background(Color.panel,in:RoundedRectangle(cornerRadius:8))
                }.buttonStyle(.plain)
            }
        }
    }
}

private struct CheckpointPreview:View {
    @EnvironmentObject private var studio:Studio
    let base:Workspace
    let entry:Entry
    @State private var cache:ArtifactFiles?
    var body:some View {
        Group {
            if let cache {
                let item=ResultItem(id:entry.path,name:(entry.path as NSString).lastPathComponent,source:.project(entry),detail:"Checkpoint \(base.head.revision)")
                let catalog=JobArtifacts(tool:nil,summary:nil,items:[item],deleted:[],scope:base.scope,files:[entry.path:entry])
                ArtifactDetail(item:item,catalog:catalog,files:cache)
            } else {ProgressView()}
        }.onAppear {
            if cache==nil { cache=ArtifactFiles { guard studio.space?.scope==base.scope else {throw Issue.stale};return try await studio.client() } }
        }
    }
}

struct FileDetail:View {
    @EnvironmentObject private var editor:EditorSession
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
                NavigationLink { CheckpointPreview(base:space,entry:entry) } label:{Label("Open full preview",systemImage:"arrow.up.left.and.arrow.down.right")}
                Button {editor.sheet=nil;editor.compose(file:entry)} label:{Label("Ask Codex about this file",systemImage:"sparkles")}
                    .disabled(editor.sending || s.space?.scope != space.scope || s.space?.manifest.files.contains(entry) != true)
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
            Text(changed ? "Your combined text" : "Edit note").font(.headline)
            TextEditor(text:$text).font(.system(.subheadline,design:.monospaced)).frame(minHeight:175).accessibilityLabel("Note text")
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
                Button("Keep my text on the reviewed base") { original=blob.h;error=nil }
                Button("Copy workspace text into editor") { text=comparison;original=blob.h;error=nil }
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

struct DesktopTransfer:View {
    @EnvironmentObject private var studio:Studio
    let job:Job
    @State private var prompt:String?
    @State private var base:Workspace?
    @State private var selection:DesktopDevice?
    @State private var sending=false
    @State private var message:String?
    @State private var ticket=UUID()
    private var available:[DesktopDevice] {studio.devices.filter{$0.ready && $0.desktopFirst==true}}
    var body:some View {
        List {
            Section("Source"){
                Text(job.title)
                Text(job.id).font(.caption.monospaced())
                if let base {Text("Current checkpoint "+String(base.head.revision))}
            }
            if let prior=studio.devices.first(where:{$0.transfers?.contains(where:{$0.source==job.id})==true}){
                Label("Sent to "+prior.name,systemImage:"desktopcomputer")
            }
            if let prompt {
                Section("Review the request"){Text(prompt).font(.callout).textSelection(.enabled)}
                Section {
                    ForEach(available){device in
                        Button {selection=device} label:{Label(device.name,systemImage:"desktopcomputer")}
                    }
                    if available.isEmpty { Text("No desktop is ready. Connect a computer in desktop-first mode or refresh after its pending request finishes.") }
                } header:{Text("Choose a desktop")} footer:{
                    Text("This desktop prepares a plan for approval. It uses local tools first and can use configured cloud tools when unavailable. Costs and approvals still apply.")
                }
            }
            if sending {ProgressView()}
            if let message {Text(message).font(.callout)}
        }
        .navigationTitle("Send to desktop").disabled(sending)
        .confirmationDialog("Send for planning on "+(selection?.name ?? "this desktop")+"?",isPresented:Binding(get:{selection != nil},set:{if !$0 {selection=nil}}),titleVisibility:.visible,presenting:selection){ device in
            Button("Send to "+device.name){Task{await send(device)}}
        }
        .task {await load()}.refreshable{await load()}
    }
    private func load() async {
        await studio.sync();await studio.pollDesktops()
        guard job.mayTransfer,let space=studio.space,job.projectScope==space.scope else{return}
        do {
            let original=try await studio.client().previousTask(job,in:space)
            guard original.differences.isEmpty,original.matches(space),studio.space?.scope==space.scope else{throw Issue.stale}
            let args=try JSONSerialization.data(withJSONObject:original.args,options:[.sortedKeys,.withoutEscapingSlashes])
            let text=original.args["prompt"] as? String ?? String(decoding:args,as:UTF8.self)
            let brief="Continue cloud job "+job.id+" ("+original.source.role+"/"+original.source.tool+"). Inspect existing work first. Use this desktop first and configured cloud tools only when needed. Do not repeat completed work or paid requests without approval.\n"+text
            guard brief.utf8.count<=8192 else{throw Issue.oversized}
            base=space;prompt=brief;message=nil
        } catch {base=nil;prompt=nil;message="Check the input and changed files. Start an edited copy if the original request can’t be transferred safely."}
    }
    private func send(_ device:DesktopDevice) async {
        guard !sending,let base,let prompt else{return}
        sending=true;defer{sending=false}
        do {
            let api=try await studio.client()
            let current=try await api.workspace(named:studio.workspaceName,previous:base)
            guard studio.space?.scope==base.scope,current.head==base.head,studio.snapshot.jobs[job.id]==job else{throw Issue.stale}
            _=try await api.runOnDesktop(device,in:base,id:ticket,prompt:prompt,source:job)
            message="Sent to "+device.name+". Watch Workflows for its plan."
            self.prompt=nil
        } catch let conflict as ActionConflict {
            message=studio.conflictMessage(conflict,feed:device.feed,ticket:ticket)
        } catch {message="Couldn’t confirm delivery. Refresh and check the destination and request history."}
        await studio.pollDesktops()
    }
}
