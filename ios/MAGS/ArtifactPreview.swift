import SwiftUI
import WebKit
import QuickLook
import AVKit
import ImageIO
import UniformTypeIdentifiers

struct ServiceJobTitle:View {
    @EnvironmentObject private var studio:Studio
    let job:Job
    @State private var tool:String?
    var body:some View {
        Text(tool ?? job.title)
            .task(id:"\(job.commit)/\(job.input)") {
                tool=nil
                guard job.plan==["project.run"] else {return}
                do {
                    let bytes=try await studio.client().object(job.commit,job.input)
                    let request=try JSONSerialization.jsonObject(with:bytes) as? [String:Any]
                    guard let name=request?["tool"] as? String,name.isLabel else{return}
                    try Task.checkCancellation()
                    tool=name=="codex" ? "Codex":name.replacingOccurrences(of:"_",with:" ").capitalized
                } catch {}
            }
    }
}


struct JobOutputPanel:View {
    @EnvironmentObject private var studio:Studio
    let job:Job
    let bytes:Data
    @State private var catalog:JobArtifacts?
    @State private var files:ArtifactFiles?
    @State private var warning:String?
    @State private var retry=0
    var body:some View {
        Group {
            if let catalog,let files {
                if let tool=catalog.tool {Text(tool.replacingOccurrences(of:"_",with:" ").capitalized).font(.headline)}
                if let summary=catalog.summary { Text(summary).font(.subheadline) }
                if let scope=catalog.scope {
                    if let report=catalog.inspection,let entry=catalog.files[report.scene] {
                        NavigationLink {
                            UnityInspectionView(report:report,scope:scope,original:entry)
                        } label: { Label("View scene inspection",systemImage:"list.bullet.clipboard") }
                    }
                    ForEach(Array(catalog.reviews.enumerated()),id:\.element){ n,source in
                        NavigationLink {
                            SubmittedAsset(scope:scope,source:source)
                        } label: {
                            Label(catalog.reviews.count==1 ? "Open asset review":"Open asset review \(n+1)",systemImage:"checklist")
                        }
                    }
                }
                if !catalog.listings.isEmpty {
                    NavigationLink {
                        ModelSearchResults(listings:catalog.listings)
                    } label: {
                        Label("Browse models and credits",systemImage:"square.grid.2x2")
                    }
                }
                ForEach(catalog.items.prefix(12)) { item in
                    NavigationLink { ArtifactDetail(item:item,catalog:catalog,files:files) } label:{ row(item) }
                }
                if catalog.items.count>12 {
                    NavigationLink("All \(catalog.items.count) outputs") {
                        OutputList(catalog:catalog,files:files)
                    }
                }
                if !catalog.deleted.isEmpty {
                    DisclosureGroup("Removed files (\(catalog.deleted.count))") {
                        ForEach(catalog.deleted,id:\.self){Text($0).font(.caption).textSelection(.enabled)}
                    }
                }
                if let warning { Text(warning).font(.footnote);Button("Retry project files"){retry+=1} }
            } else { ProgressView("Reading artifact…") }
        }
        .task(id:"\(job.id)-\(bytes.digest)-\(retry)") {
            warning=nil
            let parsed=JobArtifacts.inspect(bytes,job:job)
            catalog=parsed
            files=ArtifactFiles(service:{try await studio.client()})
            if parsed.tool != nil {
                do {
                    let next=try await parsed.atCheckpoint(raw:bytes,job:job,client:try await studio.client())
                    try Task.checkCancellation();catalog=next
                } catch { if !Task.isCancelled { warning="Project files could not be loaded from this job’s revision. Embedded outputs are available above." } }
            }
        }
    }
    private func row(_ item:ResultItem)->some View {
        VStack(alignment:.leading,spacing:3){Text(item.name);Text(item.detail).font(.caption).foregroundStyle(.secondary).lineLimit(2)}
    }
}

private struct UnityInspectionView:View {
    @EnvironmentObject private var studio:Studio
    let report:SceneInspection
    let scope:String
    let original:Entry
    @State private var search=""
    @State private var group="all"
    @State private var errorsOnly=false
    private var current:Entry? {
        guard let space=studio.space,space.scope==scope else {return nil}
        return space.visible.first{$0.path==original.path}
    }
    private var matches:[Int] {
        report.findings.indices.filter{ i in
            let f=report.findings[i]
            return (group=="all" || f.group==group) && (!errorsOnly || f.level=="error") &&
                (search.isEmpty || (f.object+" "+f.note+" "+f.group).localizedCaseInsensitiveContains(search))
        }
    }
    private var groups:[String] { SceneInspection.groups.filter{(report.counts[$0] ?? 0)>0} }
    private func stat(_ label:String,_ key:String)->some View {
        LabeledContent(label,value:(report.metrics[key] ?? 0).formatted())
    }
    private func areaLabel(_ key:String) -> String {
        let n=report.counts[key] ?? 0
        return "\(key.capitalized) · \(n)"
    }
    private var overview:some View {
        Section {
            Text((report.scene as NSString).lastPathComponent).font(.title2.bold())
            Text(report.scene).font(.caption.monospaced()).textSelection(.enabled)
            Label(report.summary,systemImage:report.limited ? "exclamationmark.triangle" : report.total==0 ? "checkmark.circle":"list.bullet.clipboard")
                .font(.subheadline.bold())
            if report.focus != "all" { Text("Showing "+report.focus+" findings only.").font(.caption) }
            if report.limited {Text("The scan stopped at a limit or could not read a component. Check the remaining objects in Unity.").foregroundStyle(.orange)}
            if report.truncated { Text("Showing \(report.findings.count) of \(report.total) findings. Fix the issues shown and run another check.").foregroundStyle(.orange) }
            if let latest=current {
                if latest != original {Text("The scene has changed since this report. Inspect the latest version before investigating a finding.").foregroundStyle(.orange)}
                NavigationLink {
                    WorkerToolLibrary(initial:"unity_live_eval",scene:SceneTaskInput(scope:scope,entry:latest,focus:report.focus))
                } label: { Label("Inspect current scene",systemImage:"arrow.clockwise") }
            } else {
                Text("This is a saved report. Open its workspace and sync the scene to run another check.").font(.footnote)
            }
        } footer: { Text("This checks saved scene content. PlayMode behavior and objects created at runtime need separate testing.") }
    }
    private var statistics:some View {
        Section("Scene details") {
            stat("Objects","objects")
            stat("Active objects","active")
            stat("Components","components")
            stat("Missing scripts","missingScripts")
            DisclosureGroup("Rendering, physics and audio") {
                stat("Enabled cameras","enabledCameras")
                stat("Enabled lights","enabledLights")
                stat("Renderers","renderers")
                stat("Unique materials","uniqueMaterials")
                stat("Unique meshes","uniqueMeshes")
                stat("Triangles across instances","triangles")
                stat("Vertices across instances","vertices")
                stat("Colliders","colliders")
                stat("Rigid bodies","rigidbodies")
                stat("Audio sources","audioSources")
                stat("Enabled listeners","enabledListeners")
                stat("Animators","animators")
            }
        }
    }
    @ViewBuilder private var issues:some View {
        if !report.findings.isEmpty {
            Section {
                if report.focus=="all" && groups.count>1 {
                    Picker("Area",selection:$group){
                        Text("All areas").tag("all")
                        ForEach(groups,id:\.self){ k in Text(areaLabel(k)).tag(k) }
                    }
                }
                Toggle("Errors only",isOn:$errorsOnly)
                if matches.isEmpty {Text("No findings match these filters.").foregroundStyle(.secondary)}
                ForEach(matches,id:\.self){ index in
                    let item=report.findings[index]
                    VStack(alignment:.leading,spacing:8){
                        Label(item.group.capitalized+" · "+item.level.capitalized,systemImage:item.level=="error" ? "xmark.octagon":"exclamationmark.triangle")
                            .font(.subheadline.bold()).foregroundStyle(item.level=="error" ? Color.red : Color.orange)
                        Text(item.object).font(.caption.monospaced()).textSelection(.enabled)
                        Text(item.note).textSelection(.enabled)
                        if current==original {
                            NavigationLink {
                                WorkerToolLibrary(initial:"codex",scene:SceneTaskInput(scope:scope,entry:original,prompt:report.brief(item)))
                            } label: {Label("Investigate with Codex",systemImage:"text.bubble")}
                        }
                    }.padding(.vertical,4)
                }
            } header:{Text("Findings")} footer: {Text("Numbers in brackets identify sibling positions in Unity’s hierarchy. Investigate opens an editable request for your review.") }
        }
    }
    var body:some View {
        List {
            overview
            statistics
            issues
        }
        .searchable(text:$search,prompt:"Find an object or issue")
        .navigationTitle("Scene inspection").navigationBarTitleDisplayMode(.inline)
    }
}

private struct SubmittedAsset:View {
    @EnvironmentObject var studio:Studio
    let scope:String
    let source:String
    @State private var flow:WorkspaceWorkflow?
    @State private var error:String?
    @State private var reload=0
    var body:some View {
        Group {
            if studio.space?.scope != scope { Text("Return to this job’s workspace to view the review.") }
            else if let flow { WorkflowDetail(flow:flow).id(flow.entry.blob?.h) }
            else if let error {
                VStack {Text(error);Button("Refresh"){reload+=1}}.padding()
            } else { ProgressView("Loading review…") }
        }
        .task(id:(studio.space?.head.digest ?? "")+String(reload)) {
            guard let base=studio.space, base.scope==scope else {return}
            do {
                error=nil
                let index=try await studio.reviews(in:base)
                try Task.checkCancellation()
                guard let next=index.cloud.first(where:{$0.id==source}) else {throw Issue.stale}
                flow=next
            } catch {
                if !Task.isCancelled {flow=nil;self.error=error.localizedDescription}
            }
        }
    }
}

private struct ListingThumbnail:View {
    let url:URL
    @State private var image:UIImage?
    @State private var failed=false
    var body:some View {
        Group {
            if let image { Image(uiImage:image).resizable().scaledToFit() }
            else if failed { Label("Preview unavailable",systemImage:"photo") }
            else { ProgressView() }
        }.frame(maxWidth:.infinity,minHeight:80,maxHeight:220)
        .background(.quaternary,in:RoundedRectangle(cornerRadius:12))
        .task(id:url) {
            image=nil
            failed=false
            do {
                let (bytes,response)=try await NoRedirect.session.bytes(for:URLRequest(url:url,timeoutInterval:12))
                let limit=3*1024*1024
                guard let http=response as? HTTPURLResponse,http.statusCode==200,http.url==url,
                      http.expectedContentLength<=limit,http.mimeType?.hasPrefix("image/")==true else { throw Issue.invalid }
                var data=Data()
                for try await byte in bytes {
                    guard data.count<limit else { throw Issue.invalid }
                    data.append(byte)
                }
                try Task.checkCancellation()
                guard let source=CGImageSourceCreateWithData(data as CFData,nil),
                      let frame=CGImageSourceCreateThumbnailAtIndex(source,0,[
                          kCGImageSourceCreateThumbnailFromImageAlways:true,kCGImageSourceCreateThumbnailWithTransform:true,
                          kCGImageSourceThumbnailMaxPixelSize:800] as CFDictionary) else { throw Issue.invalid }
                image=UIImage(cgImage:frame)
            } catch { if !Task.isCancelled { failed=true } }
        }
    }
}

private struct ModelSearchResults:View {
    let listings:[ModelListing]
    @State private var previews=false
    @State private var compatible=false
    @State private var search=""
    var filtered:[ModelListing] {
        listings.filter { model in
            (!compatible || model.allowed) &&
            (search.isEmpty || [model.name,model.creator,model.license].joined(separator:" ").localizedCaseInsensitiveContains(search))
        }
    }
    var body:some View {
        List {
            Section {
                Toggle("Passes project license check",isOn:$compatible)
                Toggle("Load images from Sketchfab",isOn:$previews)
            } footer: {
                Text("Open the original listing to confirm the license and download options. Images load from Sketchfab when enabled.")
            }
            if filtered.isEmpty { Text("No matches. Try clearing a filter.").foregroundStyle(.secondary) }
            ForEach(filtered) { model in
                VStack(alignment:.leading,spacing:8){
                    if previews,let thumbnail=model.thumbnail {
                        ListingThumbnail(url:thumbnail)
                    }
                    Text(model.name).font(.headline).textSelection(.enabled)
                    Text(model.creator).foregroundStyle(.secondary).textSelection(.enabled)
                    Label(model.license,systemImage:model.allowed ? "checkmark.circle" : "exclamationmark.triangle")
                        .font(.subheadline.weight(.semibold)).foregroundStyle(model.allowed ? Color.green : Color.orange)
                    if let count=model.triangles { Text("\(count.formatted()) triangles"+(model.animated ? " · Animated":"")).font(.caption) }
                    if !model.allowed { Text("Blocked by project policy").font(.caption.bold()) }
                    DisclosureGroup("Credit and license details") {
                        VStack(alignment:.leading,spacing:10) {
                            if !model.reason.isEmpty { Text(model.reason) }
                            if !model.attribution.isEmpty { Text(model.attribution) }
                            Text(model.id).font(.caption.monospaced())
                        }.textSelection(.enabled).font(.footnote).frame(maxWidth:.infinity,alignment:.leading)
                    }
                    Link(destination:model.url){ Label("Open on Sketchfab",systemImage:"arrow.up.right.square") }.buttonStyle(.borderless)
                }.padding(.vertical,8)
            }
        }
        .searchable(text:$search,prompt:"Model, creator or license")
        .navigationTitle("Model results")
    }
}

private struct OutputList:View {
    let catalog:JobArtifacts
    let files:ArtifactFiles
    @State private var search=""
    var body:some View {
        List(catalog.items.filter{search.isEmpty || ($0.name+" "+$0.detail).localizedCaseInsensitiveContains(search)}){item in
            NavigationLink {ArtifactDetail(item:item,catalog:catalog,files:files)} label:{
                VStack(alignment:.leading){Text(item.name);Text(item.detail).font(.caption).foregroundStyle(.secondary)}
            }
        }.searchable(text:$search,prompt:"Find output").navigationTitle("Job outputs")
    }
}

private let models:Set<String>=["gltf","glb","fbx","obj","stl","ply","dae","3mf","3ds"]
private let audioTypes:Set<String>=["wav","mp3","m4a","aac","aif","aiff","caf","flac","ogg","opus"]
private let movieTypes:Set<String>=["mp4","mov","m4v","webm","mkv","avi"]
private let textTypes:Set<String>=["txt","md","markdown","json","toml","yaml","yml","unity","prefab","asset","mat","anim","controller","meta","asmdef","shader","shadergraph","compute","cginc","hlsl","glsl","cs","js","mjs","ts","swift","rs","py","lua","cpp","c","h","html","xml","uxml","uss","css","csv","tsv","log","gitattributes","gitignore","srt","vtt","usda","mtl"]

private struct MotionPreview:View {
    let image:CGImageSource
    let count:Int
    let open:()->Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var phase
    @State private var playing=false
    @State private var index=0
    private func duration(_ n:Int)->Double {
        let properties=CGImageSourceCopyPropertiesAtIndex(image,n,nil) as? [String:Any]
        for container in ["{GIF}","{PNG}","{WebP}","{HEICS}"] {
            if let values=properties?[container] as? [String:Any],
               let delay=(values["UnclampedDelayTime"] ?? values["DelayTime"]) as? NSNumber,delay.doubleValue>0 {
                return min(30,max(1.0/60,delay.doubleValue))
            }
        }
        return 0.125
    }
    var body:some View {
        VStack(spacing:12) {
            if let frame=CGImageSourceCreateThumbnailAtIndex(image,index,[
                kCGImageSourceCreateThumbnailFromImageAlways:true,kCGImageSourceCreateThumbnailWithTransform:true,
                kCGImageSourceShouldCache:false,kCGImageSourceThumbnailMaxPixelSize:1024] as CFDictionary) {
                Button(action:open) { Image(uiImage:UIImage(cgImage:frame)).resizable().scaledToFit().frame(maxWidth:.infinity) }
                    .accessibilityLabel("Open full-size animation")
            }
            HStack {
                Button { playing.toggle() } label: {
                    Image(systemName:playing ? "pause.fill":"play.fill").frame(width:42,height:42)
                }.accessibilityLabel(playing ? "Pause animation":"Play animation")
                Slider(value:Binding(get:{Double(index)},set:{playing=false;index=min(count-1,max(0,Int($0)))}),
                       in:0...Double(count-1),step:1)
                    .accessibilityLabel("Frame").accessibilityValue("\(index+1) of \(count)")
                Text("\(index+1) / \(count)").monospacedDigit().font(.caption)
            }
        }
        .onAppear { playing = !reduceMotion && count<=240 }
        .onChange(of:reduceMotion){_,value in if value { playing=false }}
        .task(id:playing && phase == .active) {
            while !Task.isCancelled && playing && phase == .active {
                do { try await Task.sleep(for:.seconds(duration(index))) } catch { return }
                if !Task.isCancelled && playing { index=(index+1)%count }
            }
        }
    }
}

struct ArtifactDetail:View {
    let first:ResultItem
    @State private var selected:ResultItem?
    var item:ResultItem {selected ?? first}
    init(item:ResultItem,catalog:JobArtifacts,files:ArtifactFiles) {
        self.first=item
        self.catalog=catalog
        self.files=files
    }
    private var frames:[ResultItem] {
        catalog.items.filter { $0.detail=="Single view" || $0.detail=="All views" || $0.detail=="Animation" }
    }
    private func jump(_ next:ResultItem) {
        url=nil; error=nil; systemPreview=nil
        selected=next
    }
    @ViewBuilder private var frameControls:some View {
        let views=frames
        if views.count>1,let n=views.firstIndex(where:{$0.id==item.id}) {
            HStack {
                Button { if n>0 {jump(views[n-1])} } label:{Image(systemName:"chevron.left").frame(width:44,height:44)}
                    .disabled(n==0).accessibilityLabel("Previous view")
                Spacer()
                Menu {
                    ForEach(views) { view in
                        Button { jump(view) } label: {
                            Label(view.name,systemImage:view.id==item.id ? "checkmark":"photo")
                        }
                    }
                } label: { Label("View \(n+1) of \(views.count)",systemImage:"square.grid.2x2") }
                Spacer()
                Button { if n+1<views.count {jump(views[n+1])} } label:{Image(systemName:"chevron.right").frame(width:44,height:44)}
                    .disabled(n==views.count-1).accessibilityLabel("Next view")
            }.buttonStyle(.bordered)
        }
    }
    let catalog:JobArtifacts
    let files:ArtifactFiles
    @State private var url:URL?
    @State private var error:String?
    @State private var retry=0
    @State private var systemPreview:URL?
    var body:some View {
        Group {
            if let url {
                let ext=url.pathExtension.lowercased()
                ScrollView {
                    VStack(alignment:.leading,spacing:16) {
                        frameControls
                        if models.contains(ext) {
                            ArtifactModel(item:item,url:url,catalog:catalog,files:files).frame(height:420)
                        } else if ["ogg","opus","mid","midi"].contains(ext) {
                            ArtifactModel(item:item,url:url,catalog:catalog,files:files,audio:true).frame(height:240)
                        } else if audioTypes.contains(ext) {
                            AudioOutput(url:url)
                        } else if movieTypes.contains(ext) {
                            MediaOutput(url:url,audio:false)
                        } else if ["gif","png","webp","apng"].contains(ext), let source=CGImageSourceCreateWithURL(url as CFURL,nil),CGImageSourceGetCount(source)>1 {
                            MotionPreview(image:source,count:CGImageSourceGetCount(source)) {systemPreview=url}.id(url)
                        } else if let image=CGImageSourceCreateWithURL(url as CFURL,nil),CGImageSourceGetCount(image)>0,
                                  let frame=CGImageSourceCreateThumbnailAtIndex(image,0,[kCGImageSourceCreateThumbnailFromImageAlways:true,kCGImageSourceCreateThumbnailWithTransform:true,kCGImageSourceThumbnailMaxPixelSize:2048] as CFDictionary) {
                            Button { systemPreview=url } label:{ Image(uiImage:UIImage(cgImage:frame)).resizable().scaledToFit().frame(maxWidth:.infinity) }.accessibilityLabel("Open full-size image")
                            if CGImageSourceGetCount(image)>1 { Text("\(CGImageSourceGetCount(image)) frames").font(.caption) }
                        } else if ["pdf","svg","usdz","usd","usdc","doc","docx","ppt","pptx","rtf","xls","xlsx"].contains(ext),QLPreviewController.canPreview(url as NSURL) {
                            NativeArtifactPreview(url:url).frame(height:440)
                        } else if textTypes.contains(ext) || looksLikeText(url) {
                            TextOutput(url:url)
                        } else if ext=="zip" {
                            ArchiveListing(url:url)
                        } else if QLPreviewController.canPreview(url as NSURL) {
                            NativeArtifactPreview(url:url).frame(height:440)
                        } else { FileInspection(url:url) }
                        if let scope=catalog.scope,case .project(let file)=item.source,
                           let selection=StagedReviewInput(scope:scope,entry:file) {
                            NavigationLink {
                                WorkerToolLibrary(initial:"submit_for_review",selection:selection)
                            } label: { Label("Submit this asset for review",systemImage:"checklist") }.buttonStyle(.bordered)
                        }
                        HStack { ShareLink(item:url){Label("Share original",systemImage:"square.and.arrow.up")}
                            Spacer()
                            if QLPreviewController.canPreview(url as NSURL) { Button("Quick Look"){systemPreview=url} }
                        }
                        if models.contains(ext)||audioTypes.contains(ext)||movieTypes.contains(ext)||["mid","midi"].contains(ext) {
                            DisclosureGroup("File details"){FileInspection(url:url)}
                        }
                        Text(item.detail).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                    }.padding()
                }
            } else if let error { VStack{Text(error);Button("Retry"){retry+=1}}.padding() }
            else { ProgressView("Loading verified output…") }
        }.navigationTitle(item.name).navigationBarTitleDisplayMode(.inline)
        .quickLookPreview($systemPreview)
        .task(id:"\(item.id)-\(retry)") {
            error=nil;url=nil
            do { let file=try await files.url(item,in:catalog);try Task.checkCancellation();url=file }
            catch {if !Task.isCancelled {self.error=error.localizedDescription}}
        }
    }
}

private func prefixBytes(_ url:URL,_ n:Int)->Data {
    guard let f=try? FileHandle(forReadingFrom:url) else {return Data()}
    defer{try? f.close()};return (try? f.read(upToCount:n)) ?? Data()
}
private func looksLikeText(_ url:URL)->Bool {
    let bytes=prefixBytes(url,2048)
    return !bytes.isEmpty && !bytes.contains(0) && String(data:bytes,encoding:.utf8) != nil
}
private func fileSize(_ url:URL)->Int {
    (try? url.resourceValues(forKeys:[.fileSizeKey]).fileSize) ?? 0
}
private struct ArchiveListing:View {
    let url:URL
    @State private var entries:[String]=[]
    @State private var inspected=false
    var body:some View {
        VStack(alignment:.leading,spacing:8){
            if !entries.isEmpty {
                Text("Archive contents").font(.headline)
                ForEach(Array(entries.prefix(200).enumerated()),id:\.offset){ _,name in Text(name).font(.caption.monospaced()).textSelection(.enabled) }
                if entries.count>200 {Text("Showing 200 of \(entries.count) entries.").font(.caption)}
            } else if inspected {FileInspection(url:url)} else {ProgressView("Reading archive…")}
        }.task{idRead()}
    }
    private func idRead(){
        defer{inspected=true}
        guard let f=try? FileHandle(forReadingFrom:url) else{return};defer{try? f.close()}
        func u16(_ d:Data,_ i:Int)->Int {Int(d[i])|Int(d[i+1])<<8}
        func u32(_ d:Data,_ i:Int)->Int {u16(d,i)|u16(d,i+2)<<16}
        let size=fileSize(url),start=max(0,size-65557)
        guard size>=22,(try? f.seek(toOffset:UInt64(start))) != nil,let tail=try? f.readToEnd(),
              let end=tail.range(of:Data([80,75,5,6]),options:.backwards)?.lowerBound,end+22<=tail.count else{return}
        let offset=u32(tail,end+16),length=u32(tail,end+12)
        guard length<=8388608,offset<=size-length,(try? f.seek(toOffset:UInt64(offset))) != nil,
              let bytes=try? f.read(upToCount:length) else{return}
        var i=0,names:[String]=[]
        while i+46<=bytes.count && names.count<24000 {
            guard u32(bytes,i)==0x02014b50 else{return}
            let n=u16(bytes,i+28),next=i+46+n+u16(bytes,i+30)+u16(bytes,i+32)
            guard next<=bytes.count else{return}
            names.append(String(decoding:bytes[(i+46)..<(i+46+n)],as:UTF8.self));i=next
        }
        entries=names
    }
}


private struct FileInspection:View {
    let url:URL
    var body:some View {
        VStack(alignment:.leading,spacing:8){
            LabeledContent("Size",value:ByteCountFormatter.string(fromByteCount:Int64(fileSize(url)),countStyle:.file))
            LabeledContent("Type",value:UTType(filenameExtension:url.pathExtension)?.localizedDescription ?? (url.pathExtension.isEmpty ? "Binary file":url.pathExtension.uppercased()))
            let bytes=[UInt8](prefixBytes(url,256))
            if bytes.isEmpty {Text("Empty file").font(.caption)} else {
                Text("First \(bytes.count) bytes").font(.caption)
                ScrollView(.horizontal){Text(stride(from:0,to:bytes.count,by:16).map { i in
                    let row=bytes[i..<min(i+16,bytes.count)]
                    let hex=row.map{String(format:"%02X",$0)}.joined(separator:" ")
                    let ascii=row.map{(32...126).contains($0) ? String(UnicodeScalar($0)): "·"}.joined()
                    return String(format:"%04X  ",i)+hex+"  "+ascii
                }.joined(separator:"\n")).font(.caption.monospaced()).textSelection(.enabled)}
            }
        }
    }
}
private struct MarkdownOutput:View {
    let text:String
    private struct Block:Identifiable {
        let id:Int
        let kind:Int
        let text:String
    }
    private var blocks:[Block] {
        var output:[Block]=[],lines:[String]=[],fenced=false
        func emit(_ kind:Int){if !lines.isEmpty{output.append(Block(id:output.count,kind:kind,text:lines.joined(separator:"\n")));lines=[]}}
        for line in text.components(separatedBy:.newlines) {
            if line.hasPrefix("```") || line.hasPrefix("~~~"){emit(fenced ? -1:0);fenced.toggle();continue}
            if fenced{lines.append(line);continue}
            if line.trimmingCharacters(in:.whitespaces).isEmpty{emit(0);continue}
            let hashes=line.prefix(while:{$0=="#"}).count
            if (1...6).contains(hashes),line.dropFirst(hashes).first==" " {
                emit(0);lines=[String(line.dropFirst(hashes+1))];emit(hashes)
            } else if line.hasPrefix("- ")||line.hasPrefix("* "){
                emit(0);lines=["• "+String(line.dropFirst(2))];emit(0)
            } else {lines.append(line)}
        }
        emit(fenced ? -1:0);return output
    }
    var body:some View {
        ForEach(blocks){block in
            if block.kind == -1 {
                ScrollView(.horizontal){Text(block.text).font(.footnote.monospaced()).textSelection(.enabled)}.padding(8).background(.quaternary,in:RoundedRectangle(cornerRadius:6))
            } else {
                let value=(try? AttributedString(markdown:block.text,options:.init(interpretedSyntax:.inlineOnlyPreservingWhitespace))) ?? AttributedString(block.text)
                Text(value).font(block.kind==1 ? .title2:block.kind==2 ? .title3:block.kind>0 ? .headline:.body).textSelection(.enabled)
            }
        }
    }
}


private struct TextOutput:View {
    let url:URL
    @State private var wrap=true
    @State private var formatted=true
    @State private var page=0
    private let strideBytes=32768
    var body:some View {
        let size=fileSize(url)
        let ext=url.pathExtension.lowercased()
        let pages=max(1,(size+strideBytes-1)/strideBytes)
        VStack(alignment:.leading,spacing:10) {
            Toggle("Wrap lines",isOn:$wrap)
            if ["md","markdown","json"].contains(ext) && pages==1 {Toggle("Formatted",isOn:$formatted)}
            let text=readPage()
            if ["md","markdown"].contains(ext),formatted,pages==1 {
                MarkdownOutput(text:text)
            } else if wrap {Text(text).font(.footnote.monospaced()).textSelection(.enabled).frame(maxWidth:.infinity,alignment:.leading)}
            else {ScrollView(.horizontal){Text(text).font(.footnote.monospaced()).textSelection(.enabled).fixedSize()}}
            if pages>1 {HStack{Button("Previous"){page-=1}.disabled(page==0);Spacer();Text("\(page+1) / \(pages)");Spacer();Button("Next"){page+=1}.disabled(page==pages-1)}}
        }
    }
    private func readPage()->String {
        guard let f=try? FileHandle(forReadingFrom:url) else {return ""}
        defer{try? f.close()}
        try? f.seek(toOffset:UInt64(page*strideBytes))
        let chunk=(try? f.read(upToCount:strideBytes+3)) ?? Data()
        var lo=0,hi=min(strideBytes,chunk.count)
        if page>0 {while lo<min(3,chunk.count),chunk[lo]&0xC0==0x80{lo+=1}}
        while hi<chunk.count,chunk[hi]&0xC0==0x80{hi+=1}
        let data=Data(chunk[lo..<max(lo,hi)])
        if page==0,fileSize(url)<=strideBytes,url.pathExtension.lowercased()=="json",formatted,
           let object=try? JSONSerialization.jsonObject(with:data),JSONSerialization.isValidJSONObject(object),
           let pretty=try? JSONSerialization.data(withJSONObject:object,options:[.prettyPrinted,.sortedKeys,.withoutEscapingSlashes]) {return String(decoding:pretty,as:UTF8.self)}
        return String(decoding:data,as:UTF8.self)
    }
}

private struct AudioOutput:View {
    let url:URL
    @State private var player:AVAudioPlayer?
    @State private var bars:[Float]=[]
    @State private var playing=false
    @State private var fallback=false
    @State private var position:Double=0
    @State private var seeking=false
    var body:some View {
        if fallback { MediaOutput(url:url,audio:true) }
        else {
            VStack(alignment:.leading,spacing:12) {
                if let player {
                    if !bars.isEmpty {
                        Canvas { context,size in
                            let width=size.width/CGFloat(bars.count)
                            for (i,value) in bars.enumerated() {
                                let height=max(2,size.height*CGFloat(value))
                                let rect=CGRect(x:CGFloat(i)*width,y:(size.height-height)/2,width:max(1,width-1),height:height)
                                context.fill(Path(roundedRect:rect,cornerRadius:1),with:.color(Double(i)/Double(bars.count)<=position/max(player.duration,0.001) ? .accentColor:.secondary))
                            }
                        }.frame(height:76).accessibilityLabel("Audio waveform")
                    }
                    HStack {
                        Button {
                            if player.isPlaying {player.pause();playing=false}
                            else {
                                do {
                                    try AVAudioSession.sharedInstance().setCategory(.playback)
                                    try AVAudioSession.sharedInstance().setActive(true)
                                    if player.currentTime>=player.duration-0.02 {player.currentTime=0}
                                    playing=player.play()
                                } catch {fallback=true}
                            }
                        } label:{Label(playing ? "Pause":"Play",systemImage:playing ? "pause.fill":"play.fill")}
                        Spacer()
                        Text(time(position)+" / "+time(player.duration)).monospacedDigit().font(.caption)
                    }
                    Slider(value:$position,in:0...max(0.001,player.duration),onEditingChanged:{ editing in
                        seeking=editing;if !editing{player.currentTime=position}
                    }).accessibilityLabel("Playback position")
                    Text("\(player.numberOfChannels) channel\(player.numberOfChannels==1 ? "" : "s")").font(.caption).foregroundStyle(.secondary)
                } else { ProgressView("Preparing audio…") }
            }.task(id:url){
                do {
                    let p=try AVAudioPlayer(contentsOf:url);guard p.prepareToPlay() else {fallback=true;return}
                    player=p
                    bars=await Task.detached(priority:.utility){waveform(url)}.value
                    while !Task.isCancelled {
                        try await Task.sleep(for:.milliseconds(150))
                        if playing && !p.isPlaying {playing=false;if !seeking{position=p.duration}}
                        else if !seeking && p.isPlaying {position=p.currentTime}
                    }
                } catch {if !Task.isCancelled{fallback=true}}
            }.onDisappear{player?.stop()}
        }
    }
    private func time(_ seconds:Double)->String {
        let n=Int(max(0,seconds));return String(format:"%d:%02d",n/60,n%60)
    }
}
private func waveform(_ url:URL)->[Float] {
    guard let f=try? AVAudioFile(forReading:url),f.length>0,let buffer=AVAudioPCMBuffer(pcmFormat:f.processingFormat,frameCapacity:2048) else {return []}
    var peaks=[Float](repeating:0,count:Int(min(96,f.length)))
    for i in peaks.indices {
        f.framePosition=Int64(i)*f.length/Int64(peaks.count)
        let count=AVAudioFrameCount(min(Int64(buffer.frameCapacity),f.length-f.framePosition))
        guard (try? f.read(into:buffer,frameCount:count)) != nil,let channels=buffer.floatChannelData else {return []}
        var peak:Float=0
        for c in 0..<Int(buffer.format.channelCount) {
            for n in 0..<Int(buffer.frameLength){peak=max(peak,abs(channels[c][n]))}
        }
        peaks[i]=peak
    }
    let maxPeak=max(peaks.max() ?? 0,0.000001)
    return peaks.map{sqrt($0/maxPeak)}
}


private struct MediaOutput:View {
    let url:URL
    let audio:Bool
    @State private var player:AVPlayer?
    @State private var failed=false
    var body:some View {
        Group {
            if failed {
                VStack(alignment:.leading){Text("This codec could not be played on this device.");FileInspection(url:url)}
            } else if let player {
                VideoPlayer(player:player).frame(minHeight:audio ? 135:250)
                    .accessibilityLabel(audio ? "Audio player":"Video player")
                    .onReceive(NotificationCenter.default.publisher(for:.AVPlayerItemFailedToPlayToEndTime,object:player.currentItem)){_ in failed=true}
            } else {ProgressView("Preparing playback…")}
        }.task(id:url){
            let asset=AVURLAsset(url:url)
            do { guard try await asset.load(.isPlayable) else {failed=true;return}
                try Task.checkCancellation();player=AVPlayer(playerItem:AVPlayerItem(asset:asset))
            } catch { if !Task.isCancelled {failed=true} }
        }.onDisappear{player?.pause()}
    }
}
private struct NativeArtifactPreview:UIViewControllerRepresentable {
    let url:URL
    final class Source:NSObject,QLPreviewControllerDataSource {
        let url:URL;init(_ url:URL){self.url=url}
        func numberOfPreviewItems(in controller:QLPreviewController)->Int {1}
        func previewController(_ controller:QLPreviewController,previewItemAt index:Int)->QLPreviewItem {url as NSURL}
    }
    func makeCoordinator()->Source {Source(url)}
    func makeUIViewController(context:Context)->QLPreviewController {
        let vc=QLPreviewController();vc.dataSource=context.coordinator;return vc
    }
    func updateUIViewController(_ controller:QLPreviewController,context:Context){}
}

