import SwiftUI
import ImageIO

/// Keep scroll-driven previews bounded. Each web view is released as soon
/// as its local canvas has been captured, or on cancellation and timeout.
@MainActor private final class MeshPreviews {
    static let shared=MeshPreviews()
    private let images=NSCache<NSString,UIImage>()
    private var slots=Set<UUID>()
    private init(){images.totalCostLimit=32*1024*1024;images.countLimit=48}
    func peek(_ key:String)->UIImage? {images.object(forKey:key as NSString)}
    func put(_ image:UIImage,key:String){
        images.setObject(image,forKey:key as NSString,cost:(image.cgImage?.bytesPerRow ?? 0)*(image.cgImage?.height ?? 0))
    }
    func acquire(_ id:UUID) async throws {
        while slots.count>=2 {try await Task.sleep(for:.milliseconds(125))}
        try Task.checkCancellation()
        slots.insert(id)
    }
    func release(_ id:UUID){slots.remove(id)}
}

struct MeshThumbnail:View {
    let entry:Entry
    let base:Workspace
    let scope:String
    @EnvironmentObject private var studio:Studio
    @Environment(\.colorScheme) private var scheme
    @State private var image:UIImage?
    @State private var staging:Preview?
    @State private var failed=false
    private struct Preview {
        let id:UUID
        let item:ResultItem
        let url:URL
        let catalog:JobArtifacts
        let files:ArtifactFiles
    }
    private var key:String {scope+"/"+base.scope+"/"+base.head.digest+"/"+entry.path+"/"+(entry.blob?.h ?? "")+"/"+String(scheme == .light)}
    var body:some View {
        GeometryReader {metric in
            ZStack {
                Color.panel
                if let image {
                    Image(uiImage:image).resizable().scaledToFill()
                } else {
                    Image(systemName:"cube").font(.title).foregroundStyle(Color.quiet)
                    if let preview=staging {
                        ArtifactModel(item:preview.item,url:preview.url,catalog:preview.catalog,files:preview.files,
                                      thumbnailOnly:true,light:scheme == .light) {images,_ in
                            guard staging?.id==preview.id,studio.space?.scope==scope else{return}
                            if let first=images.first {
                                MeshPreviews.shared.put(first,key:key);image=first
                            } else {failed=true}
                            staging=nil
                        }.id(preview.id).allowsHitTesting(false).opacity(0.01)
                    }
                }
            }.frame(width:metric.size.width,height:metric.size.height).clipped()
        }.task(id:key){await render()}
    }
    @MainActor private func render() async {
        let queue=MeshPreviews.shared,id=UUID()
        staging=nil;image=queue.peek(key);failed=false
        guard image==nil,studio.space?.scope==scope,ProjectThumbnail.mesh(entry) else{return}
        do {
            try await Task.sleep(for:.milliseconds(180))
            try await queue.acquire(id);defer{queue.release(id)}
            if let available=queue.peek(key) {image=available;return}
            let item=ResultItem(id:entry.path,name:(entry.path as NSString).lastPathComponent,source:.project(entry),detail:entry.path)
            let directory=(entry.path as NSString).deletingLastPathComponent
            var related=[String:Entry](),remaining=12*1024*1024
            for row in base.visible where (row.path as NSString).deletingLastPathComponent==directory {
                guard let size=row.blob?.size,size<=remaining,related.count<24,
                      ["png","jpg","jpeg","mtl","tga","bin","webp"].contains((row.path as NSString).pathExtension.lowercased()) else{continue}
                related[row.path]=row;remaining-=size
            }
            let catalog=JobArtifacts(tool:nil,summary:nil,items:[item],deleted:[],scope:base.scope,files:related)
            let store=ArtifactFiles { [weak studio] in
                guard let studio,studio.space?.scope==scope else {throw Issue.stale}
                return try await studio.client()
            }
            let url=try await store.url(item,in:catalog)
            try Task.checkCancellation()
            guard studio.space?.scope==scope else{return}
            staging=Preview(id:id,item:item,url:url,catalog:catalog,files:store)
            for _ in 0..<300 where staging?.id==id {
                try await Task.sleep(for:.milliseconds(100))
            }
        }catch {if !Task.isCancelled {failed=true}}
        if staging?.id==id {staging=nil}
    }
}

struct SavedAssetRevision:Codable,Identifiable {
    let id:String
    let number:Int
    let head,notes,scope:String
    let entries:[Entry]
    var catalog:JobArtifacts {
        let items=entries.map{ResultItem(id:$0.path,name:($0.path as NSString).lastPathComponent,source:.project($0),detail:$0.path)}
        return JobArtifacts(tool:nil,summary:nil,items:items,deleted:[],scope:scope,
                            files:Dictionary(entries.map{($0.path,$0)},uniquingKeysWith:{a,_ in a}))
    }
}
struct RevisionShelf {
    let file:URL
    struct Record:Codable {
        let key:String
        let value:SavedAssetRevision
    }
    func remember(_ detail:MacAsset.Detail,asset:MacAsset,feed:String,workspace:Workspace) throws -> SavedAssetRevision? {
        let name=detail.assetId ?? detail.files[0].destination
        let key=Data([feed,detail.idea,detail.role,detail.kind,name].joined(separator:"\0").utf8).digest
        var saved=FileManager.default.fileExists(atPath:file.path) ? try JSONDecoder().decode([Record].self,from:Data(contentsOf:file)):[]
        let prior=saved.filter{$0.key==key && $0.value.number<detail.revision && $0.value.scope==workspace.scope}.max{$0.value.number<$1.value.number}
        let current=SavedAssetRevision(id:asset.digest,number:detail.revision,head:detail.head,notes:detail.notes,
                                     scope:workspace.scope,entries:try detail.matchingFiles(in:workspace))
        saved.removeAll{$0.key==key && $0.value.number==detail.revision}
        saved.insert(Record(key:key,value:current),at:0)
        try JSONEncoder().encode(Array(saved.prefix(60))).write(to:file,options:[.atomic,.completeFileProtection])
        return prior?.value
    }
}

struct AssetComparison:View {
    let prior:SavedAssetRevision?
    let detail:MacAsset.Detail
    let catalog:JobArtifacts
    let files:ArtifactFiles
    @Environment(\.dismiss) private var dismiss
    var body:some View {
        NavigationStack {
            List {
                Section("Revision \(detail.revision) · Current") {
                    Text(detail.notes.isEmpty ? "No revision notes":detail.notes)
                    ForEach(catalog.items){item in
                        NavigationLink {ArtifactDetail(item:item,catalog:catalog,files:files)} label:{Text(item.name)}
                    }
                }
                if let prior {
                    let previous=prior.catalog
                    Section("Revision \(prior.number) · Previously verified") {
                        Text(prior.notes.isEmpty ? "No revision notes":prior.notes)
                        ForEach(previous.items) {item in
                            NavigationLink { ArtifactDetail(item:item,catalog:previous,files:files) } label:{
                                VStack(alignment:.leading,spacing:5) {
                                    Text(item.name)
                                    if let old=previous.files[item.id]?.blob {
                                        let next=catalog.files[item.id]?.blob
                                        Text(next==nil ? "Removed or renamed":old.h==next?.h ? "Unchanged":"Changed").foregroundStyle(Color.quiet)
                                        Text(old.h).font(.caption.monospaced()).textSelection(.enabled)
                                    }
                                }
                            }
                        }
                        ForEach(catalog.items.filter{row in
                            guard case .project(let file)=row.source else{return false}
                            return previous.files[file.path]==nil
                        }){item in
                            Label("Added "+item.name,systemImage:"plus")
                        }
                    }
                } else {
                    Section("Earlier revisions") {
                        Text("No earlier version has been verified on this iPhone. Open a revision to save its file references for future comparisons.")
                        if let feedback=detail.feedback,!feedback.isEmpty {Text(feedback)}
                    }
                }
            }.navigationTitle("Compare revisions").navigationBarTitleDisplayMode(.inline)
                .toolbar{Button("Done"){dismiss()}}
        }.workInspector()
    }
}

struct MacAssetReview: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    @EnvironmentObject private var studio:Studio
    let feed,scope,session:String
    let asset:MacAsset
    let detail:MacAsset.Detail
    @State private var catalog:JobArtifacts?
    @State private var files:ArtifactFiles?
    @State private var loading=false
    @State private var sending=false
    @State private var feedback=""
    @State private var problem:String?
    @State private var choice:DesktopDecision?
    @State private var ticket=UUID()
    @State private var receipt:DesktopDevice.Receipt?
    @State private var checked=0
    @State private var attempt=0
    @State private var thumbnail:UIImage?
    private var device:DesktopDevice? {
        studio.space?.scope==scope ? studio.devices.first(where:{$0.id==feed && $0.session==session}) : nil
    }
    private var current:Bool { device?.connected==true && device?.assets?.items.contains(asset)==true }
    private var enabled:Bool { current && device?.ready==true && !sending && receipt==nil }
    private var validNote:Bool { !feedback.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty && feedback.utf8.count<=4000 }
    private var total:Int { detail.files.reduce(0) { $0+$1.size } }
    private var amount:String { ByteCountFormatter.string(fromByteCount:Int64(total),countStyle:.file) }
    private var title:String { detail.assetId ?? (detail.files[0].path as NSString).lastPathComponent }
    private var fullReport:String {
        guard let json=try? JSONSerialization.jsonObject(with:Data(asset.body.utf8)),
              let bytes=try? JSONSerialization.data(withJSONObject:json,options:[.sortedKeys,.prettyPrinted,.withoutEscapingSlashes]) else {return asset.body}
        return String(decoding:bytes,as:UTF8.self)
    }
    @State private var page=0
    @State private var compare=false
    @State private var reviewing=false
    @State private var revising=false
    @State private var previous:SavedAssetRevision?
    @State private var primaryURL:URL?
    @State private var views:[UIImage]=[]
    @State private var angle=0
    @State private var triangles:Int?
    private var identity:DecisionIdentity {
        DecisionIdentity(scope:scope,feed:feed,idea:asset.id,kind:"asset",digest:asset.digest)
    }
    private var name:String {studio.shortDeviceName(feed)}
    private var model:Bool {
        guard let primaryURL else{return false}
        return ["obj","fbx","gltf","glb","3ds","3mf","ply","stl","dae"].contains(primaryURL.pathExtension.lowercased())
    }
    var body:some View {
        ScrollView {
            VStack(alignment:.leading,spacing:12) {
                Text(title).font(.largeTitle.bold()).textSelection(.enabled)
                Label(name+" · "+(current ? "Awaiting review":"Review changed"),systemImage:"desktopcomputer").foregroundStyle(Color.quiet)
                if let receipt {DesktopReceiptLine(receipt:receipt,device:device)}
                else if identity.pending(on:device) {PendingPhoneDecision(identity:identity,device:device)}
                else if !current {Label("The Mac, asset or branch changed. Open the latest request.",systemImage:"clock").foregroundStyle(Color.caution)}
                else {
                    if let catalog,let files,let first=catalog.items.first {
                        preview(first,catalog,files)
                    } else if loading {
                        ProgressView("Verifying files · \(checked) of \(detail.files.count)",value:Double(checked),total:Double(detail.files.count))
                    } else {
                        Button("Load and verify "+amount){attempt+=1}.buttonStyle(EditorButton())
                    }
                    EditorStrip(labels:["Review","Tasks","Output"],index:$page)
                    if page==0 {review}
                    if page==1 {tasks}
                    if page==2 {output}
                    if let problem {Text(problem).foregroundStyle(Color.caution)}
                }
            }.padding(.horizontal,20).padding(.vertical,8)
        }.background(Color.ink)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {ToolbarItem(placement:.principal){ProjectSwitcherLabel(compact:true)};ToolbarItem(placement:.topBarTrailing){ProjectMenu()}}
            .safeAreaInset(edge:.bottom) {
                if current && receipt==nil && !identity.pending(on:device) {
                    let actions=typeSize.isAccessibilitySize ? AnyLayout(VStackLayout(spacing:8)):AnyLayout(HStackLayout(spacing:10))
                    actions {
                        Button("Request changes"){revising=true}.buttonStyle(EditorButton()).disabled(!enabled)
                        Button("Review import…"){reviewing=true}.buttonStyle(EditorButton(primary:true))
                            .disabled(!enabled || catalog==nil || !feedback.isEmpty)
                    }.padding(.horizontal,16).padding(.vertical,10).background(Color.chrome)
                }
            }
            .sheet(isPresented:$compare) {
                if let catalog,let files {AssetComparison(prior:previous,detail:detail,catalog:catalog,files:files)}
            }
            .sheet(isPresented:$reviewing){importSheet}
            .sheet(isPresented:$revising){feedbackSheet}
            .task(id:attempt) {
                if current && catalog==nil && (total<=12*1024*1024 || attempt>0) {await verify()}
            }.workInspector()
    }
    @ViewBuilder private func preview(_ item:ResultItem,_ catalog:JobArtifacts,_ files:ArtifactFiles)->some View {
        ZStack(alignment:.bottomTrailing) {
            if model,let primaryURL {
                ArtifactModel(item:item,url:primaryURL,catalog:catalog,files:files,angle:angle){images,count in
                    views=images;triangles=count>0 ? count:nil
                    if let image=images.first {thumbnail=image}
                }.frame(height:238).clipShape(RoundedRectangle(cornerRadius:10))
            } else if let thumbnail {
                Image(uiImage:thumbnail).resizable().scaledToFit().frame(maxWidth:.infinity,maxHeight:255)
            } else {Label(item.name,systemImage:ProjectThumbnail.symbol(item.name)).frame(maxWidth:.infinity,minHeight:90).background(Color.panel,in:RoundedRectangle(cornerRadius:12))}
            NavigationLink {ArtifactDetail(item:item,catalog:catalog,files:files).workInspector()} label:{
                Image(systemName:"arrow.up.left.and.arrow.down.right").frame(width:44,height:44).background(.ultraThinMaterial,in:Circle())
            }.accessibilityLabel("Open full preview").padding(6)
        }
        if views.count>1 {
            HStack(spacing:12) {
                ForEach(views.indices,id:\.self){i in
                    Button {angle=i} label:{
                        Image(uiImage:views[i]).resizable().scaledToFill().frame(width:82,height:54).clipShape(RoundedRectangle(cornerRadius:8))
                            .overlay(RoundedRectangle(cornerRadius:8).stroke(angle==i ? Color.linkBlue:.clear,lineWidth:2))
                    }.accessibilityLabel(i==0 ? "Front angle":"Rear angle").accessibilityAddTraits(i==angle ? .isSelected:[])
                }
            }.frame(maxWidth:.infinity)
        }
    }
    private var review:some View {
        VStack(alignment:.leading,spacing:10) {
            HStack {
                Text("Revision \(detail.revision)").font(.title2.bold());Spacer()
                Button {compare=true}label:{Label("Compare",systemImage:"square.on.square").frame(minHeight:44)}.disabled(catalog==nil)
            }
            if !detail.notes.isEmpty {Text(detail.notes).textSelection(.enabled)}
            if let note=detail.feedback,!note.isEmpty {Text("Previous feedback").font(.headline);Text(note)}
            if !feedback.isEmpty {Text("You have unsent feedback. Open Request changes to send or clear it.").foregroundStyle(Color.caution)}
            if catalog != nil {
                Divider()
                DisclosureGroup {
                    ForEach(["Branch manifest matches","File sizes match","SHA-256 hashes match"],id:\.self){row in
                        Label(row,systemImage:"checkmark").foregroundStyle(Color.signal).frame(maxWidth:.infinity,alignment:.leading).padding(.vertical,5)
                    }
                }label:{Label("3 checks passed",systemImage:"checkmark.square").frame(minHeight:44)}
            }
            fileRows
        }
    }
    @ViewBuilder private var fileRows:some View {
        if let catalog,let files {
            ForEach(catalog.items){item in
                Divider()
                NavigationLink {ArtifactDetail(item:item,catalog:catalog,files:files).workInspector()} label:{
                    HStack {
                        Label(item.name,systemImage:ProjectThumbnail.symbol(item.name))
                        Spacer()
                        if item.id==catalog.items.first?.id,let triangles {Text("\(triangles) tris").foregroundStyle(Color.quiet).font(.subheadline)}
                        Image(systemName:"chevron.right").foregroundStyle(Color.quiet)
                    }.frame(minHeight:44)
                }.buttonStyle(.plain)
            }
        }
    }
    @ViewBuilder private var tasks:some View {
        if let row=studio.desktopProgress.first(where:{$0.feed==feed && $0.row.id=="mac-"+feed+"/"+detail.idea}) {
            NavigationLink {LiveRunView(initial:row.row)} label:{DesktopRunLabel(item:row,bars:true)}.buttonStyle(.plain)
            ForEach(row.row.nodes ?? []){node in
                Label(node.title+" · "+node.status,systemImage:"point.3.connected.trianglepath.dotted")
            }
        } else {Text("The Mac hasn’t shared a task graph for this asset yet.").foregroundStyle(Color.quiet)}
        Label(ToolListing.name(detail.role),systemImage:ToolListing.icon(detail.role))
    }
    private var output:some View {
        VStack(alignment:.leading,spacing:12) {
            Text(detail.branch+" · "+String(detail.head.prefix(8))).font(.callout.monospaced()).textSelection(.enabled)
            Text(detail.kindTitle+" · "+amount)
            fileRows
            DisclosureGroup("All destinations and file hashes"){Text(verbatim:fullReport).font(.caption.monospaced()).textSelection(.enabled)}
        }
    }
    private var importSheet:some View {
        NavigationStack {
            ScrollView {
                VStack(alignment:.leading,spacing:16) {
                    HStack {
                        if let thumbnail {Image(uiImage:thumbnail).resizable().scaledToFit().frame(width:90,height:74).clipShape(RoundedRectangle(cornerRadius:10))}
                        VStack(alignment:.leading){Text(title).font(.title3.bold());Text("Revision \(detail.revision)").foregroundStyle(Color.quiet)}
                    }
                    Text("Import on "+name+"?").font(.title.bold())
                    LabeledContent("Project",value:studio.projectName)
                    Divider()
                    LabeledContent("Branch",value:detail.branch)
                    ForEach(detail.files,id:\.path){file in
                        Divider()
                        DisclosureGroup((file.destination as NSString).lastPathComponent){Text(file.destination).textSelection(.enabled).font(.footnote.monospaced())}
                    }
                    Divider()
                    if current && catalog != nil {Label(detail.files.count==1 ? "File verified":"All files verified",systemImage:"checkmark.shield").font(.headline)}
                    else {Text("This asset changed. Go back and review the latest request.").foregroundStyle(Color.caution)}
                    Text("What will happen").font(.title2.bold()).padding(.top,8)
                    Text("Creates a commit on this role’s branch. Unity may refresh.")
                    Text("Nothing will be merged or pushed.")
                }.padding(20)
            }.navigationTitle("Review import").navigationBarTitleDisplayMode(.inline)
                .toolbar{ToolbarItem(placement:.cancellationAction){Button("Cancel"){reviewing=false}}}
                .safeAreaInset(edge:.bottom){
                    VStack {
                        Button("Import on "+name) {reviewing=false;Task{await decide(.importAsset)}}.buttonStyle(EditorButton(primary:true))
                            .disabled(!enabled || catalog==nil || !feedback.isEmpty || identity.pending(on:device))
                        Button("Go back"){reviewing=false}.frame(minHeight:44)
                    }.padding(.horizontal,20).padding(.top,8).background(Color.chrome)
                }
        }.workInspector().presentationDragIndicator(.visible)
    }
    private var feedbackSheet:some View {
        NavigationStack {
            Form {
                Section("Revision \(detail.revision)") {
                    TextField("What should change?",text:$feedback,axis:.vertical).lineLimit(4...12)
                        .onChange(of:feedback){_,_ in ticket=UUID()}
                    if !feedback.isEmpty {Button("Clear feedback"){feedback=""}}
                }
                Button("Ask the agent to revise"){choice = .reviseAsset}.disabled(!enabled || !validNote)
                Button("Reject asset",role:.destructive){choice = .rejectAsset}.disabled(!enabled || !validNote)
            }.navigationTitle("Request changes").navigationBarTitleDisplayMode(.inline)
                .toolbar {Button("Close"){revising=false}}
                .confirmationDialog("Send feedback on "+title+"?",isPresented:Binding(get:{choice != nil},set:{if !$0 {choice=nil}}),titleVisibility:.visible,presenting:choice){action in
                    Button(action == .reviseAsset ? "Send to agent":"Reject asset",role:action == .rejectAsset ? .destructive:nil) {
                        revising=false;Task{await decide(action)}
                    }
                }message:{_ in Text(feedback)}
        }.workInspector()
    }
    private func verify() async {
        guard !loading,current,let base=studio.space else{return}
        loading=true;checked=0;problem=nil
        defer {loading=false}
        do {
            let name=studio.workspaceName
            guard try Workspace.scope(for:name)==base.scope else {throw Issue.stale}
            let tree=try detail.treeName(project:name)
            let link=try await studio.client()
            let workspace=try await link.workspace(named:tree)
            let entries=try detail.matchingFiles(in:workspace)
            let rows=zip(entries,detail.files).map { e,f in
                ResultItem(id:"file/"+e.path,name:(e.path as NSString).lastPathComponent,source:.project(e),detail:f.destination)
            }
            let result=JobArtifacts(tool:nil,summary:nil,items:rows,deleted:[],scope:workspace.scope,
                                    files:Dictionary(uniqueKeysWithValues:entries.map{($0.path,$0)}))
            let store=ArtifactFiles {
                guard studio.space?.scope==base.scope else {throw Issue.stale}
                return try await studio.client()
            }
            for item in rows {
                try Task.checkCancellation()
                guard current else {throw Issue.stale}
                let url=try await store.url(item,in:result)
                if checked==0 {primaryURL=url}
                if checked==0,let source=CGImageSourceCreateWithURL(url as CFURL,nil),
                   let thumb=CGImageSourceCreateThumbnailAtIndex(source,0,[
                       kCGImageSourceCreateThumbnailFromImageAlways:true,
                       kCGImageSourceCreateThumbnailWithTransform:true,
                       kCGImageSourceThumbnailMaxPixelSize:640
                   ] as CFDictionary){thumbnail=UIImage(cgImage:thumb)}
                checked+=1
            }
            try Task.checkCancellation()
            guard current else {throw Issue.stale}
            if let location=studio.projectJournalURL {
                previous=try? RevisionShelf(file:location.appendingPathExtension("revisions")).remember(detail,asset:asset,feed:feed,workspace:workspace)
            }
            catalog=result;files=store
        } catch {
            if !Task.isCancelled {problem="The agent branch hasn’t synced these exact files yet. Let the Mac finish syncing, then try again."}
        }
    }
    private func decide(_ action:DesktopDecision) async {
        guard enabled,let selected=device,let base=studio.space,
              action == .importAsset ? (catalog != nil && feedback.isEmpty) : validNote else {return}
        sending=true
        defer {sending=false}
        do {
            let link=try await studio.client()
            guard current,studio.space?.scope==base.scope,let fresh=device,fresh.ready,identity.reserve(ticket,action:action,on:fresh) else {throw Issue.stale}
            receipt=try await link.runOnDesktop(selected,in:base,id:ticket,decision:action,feedback:feedback,asset:asset)
            problem=nil
        } catch { problem="Couldn’t confirm the decision. Check Recent requests on this Mac before trying again." }
        await studio.pollDesktops()
    }
}
