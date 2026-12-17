import SwiftUI
import WebKit
import ImageIO

private struct ToolRequest {
    let item:ProjectTool
    let input:String
    let files:[String:URL]
    let base:Workspace
    let profile:Profile
    let buffer:ToolFiles
    var confirmation:String {
        let upload=files.isEmpty ? "" : " This adds \(files.count) file(s) to the shared project."
        let args = (try? JSONSerialization.jsonObject(with: Data(input.utf8))) as? [String:Any]
        let cost:String
        switch item.tool {
        case "unity_live_eval":cost=" This opens a temporary Unity Editor and checks the saved scene. It leaves project files unchanged."
        case "submit_for_review":cost=" This checks the asset and prepares a review. Applying files to the game is a separate decision."
        case "blender_queue_lock":cost=" This inspects the model in an isolated Blender session. The source stays unchanged."
        case "extmodels_search":cost=" Only the search terms and filters are sent to Sketchfab."
        case "extmodels_import":cost=" Import the declared model and its license record into this project’s staging area."
        case "voice_lines_generate":
            cost=(args?["dryRun"] as? Bool)==false ? " This records dialogue using ElevenLabs credits. Preview the lines first." : " Preview only. This counts lines without using voice credits."
        case "voice_dub":
            cost=(args?["action"] as? String)=="run" ? " This records translated lines using ElevenLabs credits." : " Planning and estimates use no voice credits."
        case "voice_list","voice_dub_status": cost=" This check uses no voice credits."
        case "audio_generate": cost=" This generates audio using ElevenLabs credits."
        case "image_generate","material_generate": cost=" This makes one paid image request with your account’s OpenAI API key and saves the result in this project."
        case "codex": cost=" This uses your selected cloud model and requires paid OpenAI API credits for Codex."
        case "model_from_text","model_from_image": cost=" Tripo uses credits."
        default: cost=" This can change files and use credits."
        }
        return upload+cost
    }
}

// The page can stage bytes selected by the owner, but cannot choose local paths or send network requests.
private final class ToolFiles {
    let directory=FileManager.default.temporaryDirectory.appendingPathComponent("mags-inputs-"+UUID().uuidString,isDirectory:true)
    var completed:[String:URL]=[:]
    var active:(file:URL,path:String,size:Int,received:Int)?
    deinit {try? FileManager.default.removeItem(at:directory)}
    func receive(_ value:[String:Any]) throws -> String {
        if let file=value["name"] as? String,let size=value["size"] as? Int {
            guard size>0,size<=268435456 else {throw Issue.oversized}
            let name=file.precomposedStringWithCanonicalMapping
            guard name.matches(#"[\p{L}\p{N}_][\p{L}\p{N}_. -]{0,180}\.[a-zA-Z0-9]{1,20}"#),
                  name.range(of:#"(?i)^(con|prn|aux|nul|com[1-9]|lpt[1-9]|private|secret[s]?|credentials?|auth|keys?)(\.|$)|\.(pem|key|pfx|p12|env|mobileprovision|token|keystore|lic|db|cer|sqlite|log|ulf|jks)$"#,options:.regularExpression)==nil,
                  let group=value["group"] as? String,UUID(uuidString:group) != nil else {throw Issue.invalid}
            let root=value["asset"] as? Bool==true ? "Assets/_Project/Imports/" : "_Staging/cloud/inputs/"
            let path=root+group.lowercased()+"/"+name
            guard !completed.keys.contains(where:{$0.lowercased()==path.lowercased()}) else {throw Issue.conflict}
            let url=directory.appendingPathComponent(UUID().uuidString)
            try FileManager.default.createDirectory(at:directory,withIntermediateDirectories:true)
            try Data().write(to:url,options:.completeFileProtection)
            active=(url,path,size,0)
            return path
        }
        guard var transfer=active,let encoded=value["chunk"] as? String,encoded.count<=700000,
              let chunk=Data(base64Encoded:encoded),!chunk.isEmpty,transfer.received+chunk.count<=transfer.size,
              value["offset"] as? Int==transfer.received else {throw Issue.invalid}
        let handle=try FileHandle(forWritingTo:transfer.file)
        defer {try? handle.close()}
        try handle.seekToEnd()
        try handle.write(contentsOf:chunk)
        transfer.received+=chunk.count
        if transfer.received==transfer.size {
            completed[transfer.path]=transfer.file
            active=nil
        } else {active=transfer}
        return transfer.path
    }
}

struct ReopenTask:View {
    let job:Job
    @EnvironmentObject private var studio:Studio
    @State private var draft:PreviousTask?
    @State private var message:String?
    @State private var attempt=0
    var body:some View {
        Group {
            if let draft {
                WorkerToolLibrary(initial:draft.source.tool,previous:draft)
            } else if let message {
                ContentUnavailableView {
                    Label("Can’t reopen this task",systemImage:"doc.badge.ellipsis")
                } description: {
                    Text(message)
                } actions: {
                    Button("Try again"){attempt+=1}
                    NavigationLink("Go to Review"){ReviewCenter()}
                }
            } else { ProgressView("Checking the previous request and files…") }
        }.task(id:attempt) {
            message=nil
            do {
                guard let base=studio.space,studio.snapshot.jobs[job.id]?.input==job.input else {throw Issue.stale}
                let api=try await studio.client()
                let result=try await api.previousTask(job,in:base)
                try Task.checkCancellation()
                guard let current=studio.space,result.matches(current),studio.snapshot.jobs[job.id]?.input==job.input else {throw Issue.conflict}
                draft=result
            } catch Issue.stale {
                message="The original workspace and checkpoint must be verifiable. Decisions, imports that need review and workflow retries must be opened from their current review."
            } catch { if !Task.isCancelled {message=error.localizedDescription} }
        }
    }
}

struct WorkerToolLibrary:View {
    var initial=""
    var preferredRole=""
    var seed:Data?=nil
    var selection:StagedReviewInput?=nil
    var scene:SceneTaskInput?=nil
    var previous:PreviousTask?=nil
    @EnvironmentObject var studio:Studio
    @State private var directory:Data?
    @State private var proposal:ToolRequest?
    @State private var message:String?
    @State private var loading=0
    @State private var submitting=false
    @State private var confirming=false
    @State private var submitted=false

    var body:some View {
        VStack(spacing:0) {
            if let previous,studio.space.map({previous.matches($0)}) != true || studio.snapshot.jobs[previous.job.id]?.input != previous.job.input {
                ContentUnavailableView("The workspace changed",systemImage:"arrow.triangle.2.circlepath",description:Text("Reopen the previous task to compare its inputs with the latest files."))
            } else if let scene,studio.space.map({scene.matches($0)}) != true {
                ContentUnavailableView("Scene changed",systemImage:"arrow.triangle.2.circlepath",description:Text("Return to the current workspace and reopen the latest version of the scene."))
            } else if let selection,studio.space.map({selection.matches($0)}) != true {
                ContentUnavailableView("File changed",systemImage:"arrow.triangle.2.circlepath",description:Text("This project no longer has the reviewed version of the file. Open its current version to continue."))
            } else if let directory,let space=studio.space {
                ToolLibraryPage(directory:directory,space:space,initial:initial,preferredRole:preferredRole,selection:selection,scene:scene,previous:previous) { role,tool,args,files,buffer in
                    guard !submitting,let profile=studio.profile,studio.space?.scope==space.scope,
                          let rows=try JSONSerialization.jsonObject(with:directory) as? [[String:Any]],
                          rows.contains(where:{$0["role"] as? String==role && $0["tool"] as? String==tool && $0["available"] as? Bool==true}) else {throw Issue.stale}
                    if let previous {
                        guard previous.matches(space),previous.source.tool==tool,previous.source.role==role,
                              studio.snapshot.jobs[previous.job.id]?.input==previous.job.input,
                              tool != "codex" || !PreviousTask.decision(args["prompt"] as? String ?? "") else {throw Issue.stale}
                    }
                    let item=ProjectTool(role:role,tool:tool)
                    let input:String
                    if item.codex {
                        guard let prompt=args["prompt"] as? String else {throw Issue.invalid}
                        input=prompt
                    } else {input=String(decoding:try JSONSerialization.data(withJSONObject:args),as:UTF8.self)}
                    _=try item.draft(input:input,space:space,commit:profile.commit)
                    proposal=ToolRequest(item:item,input:input,files:files,base:space,profile:profile,buffer:buffer)
                    message=nil
                    submitted=false
                    confirming=true
                }.id(space.scope).disabled(submitting)
            } else if message==nil {ProgressView("Loading tool directory…")}
            if submitting {ProgressView("Sending to "+studio.workspaceName+"…").padding()}
            if let message {Text(message).font(.callout).padding().textSelection(.enabled)}
            if submitted {HStack { NavigationLink("Jobs & artifacts"){ Board() }; Spacer(); NavigationLink("Live output"){LiveWorkflows()} }.padding()}
        }
        .navigationTitle(previous != nil ? "Edit a copy" : initial=="codex" ? "Codex orchestrator" : initial.hasPrefix("model_from_") ? "Asset Forge" : "Tool library")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {Button("Refresh"){loading+=1}.disabled(submitting)}
        .task(id:loading) {
            do {
                if loading==0,let seed {
                    directory=seed
                } else {
                    let api=try await studio.client()
                    directory=try await api.toolDirectory()
                }
                message=nil
            } catch {message=error.localizedDescription}
        }
        .confirmationDialog("Queue in "+studio.workspaceName+"?"+(proposal?.confirmation ?? ""),isPresented:$confirming,titleVisibility:.visible) {
            Button("Queue cloud task"){
                guard let request=proposal,!submitting else {return}
                submitting=true
                proposal=nil
                Task {await submit(request)}
            }
            Button("Cancel",role:.cancel){proposal=nil}
        }
    }
    private func submit(_ request:ToolRequest) async {
        defer {submitting=false}
        do {
            guard studio.space?.scope==request.base.scope,studio.space?.head==request.base.head,
                  studio.profile?.namespace==request.profile.namespace else {throw Issue.conflict}
            var base=request.base
            if !request.files.isEmpty {
                base=try await studio.write(in:request.base){api in try await api.addToolInputs(request.files,in:request.base)}
            }
            guard studio.space?.head==base.head,studio.space?.scope==base.scope,
                  studio.profile?.namespace==request.profile.namespace else {throw Issue.conflict}
            let draft=try request.item.draft(input:request.input,space:base,commit:request.profile.commit)
            try await studio.submitTask(draft)
            submitted=true
            message=studio.snapshot.outbox.contains(where:{$0.id==draft.id}) ? "Waiting for delivery. Open workspace sync." : "Submitted. Open Jobs & artifacts to follow this task."
        } catch Issue.conflict {
            await studio.sync()
            message="This workspace changed. Check your inputs and review the task again."
        } catch {message=error.localizedDescription}
    }
}

private struct ToolLibraryPage:UIViewRepresentable {
    let directory:Data
    let space:Workspace
    let initial:String
    let preferredRole:String
    let selection:StagedReviewInput?
    let scene:SceneTaskInput?
    let previous:PreviousTask?
    let select:(String,String,[String:Any],[String:URL],ToolFiles)throws->Void
    @MainActor final class Coordinator:NSObject,WKScriptMessageHandlerWithReply,WKNavigationDelegate,WKUIDelegate {
        var page:ToolLibraryPage
        var ready=false
        var displayed:Data?
        var head:Pointer?
        let files=ToolFiles()
        let resource=Bundle.main.url(forResource:"ToolLibrary",withExtension:"html")!
        init(_ page:ToolLibraryPage){self.page=page}
        func update(_ view:WKWebView){
            guard ready else {return}
            if displayed != page.directory,let rows=try? JSONSerialization.jsonObject(with:page.directory) {
                displayed=page.directory
                head=page.space.head
                var preset:[String:Any]=page.selection.map{["role":$0.role,"kind":$0.kind,"path":$0.entry.path]} ?? [:]
                if !page.preferredRole.isEmpty {preset["preferredRole"]=page.preferredRole}
                if let scene=page.scene {preset=["path":scene.entry.path,"focus":scene.focus,"prompt":scene.prompt ?? ""]}
                if let previous=page.previous {preset=["copy":previous.preset]}
                view.callAsyncJavaScript("window.magsFiles(paths); window.magsLoad(rows, initial, true, preset)",arguments:["rows":rows,"initial":page.initial,"preset":preset,"paths":page.space.visible.map(\.path)],in:nil,in:.page,completionHandler:nil)
            }
            if head != page.space.head {
                head=page.space.head
                view.callAsyncJavaScript("window.magsFiles(paths)",arguments:["paths":page.space.visible.map(\.path)],in:nil,in:.page,completionHandler:nil)
            }
        }
        func userContentController(_ controller:WKUserContentController,didReceive message:WKScriptMessage,replyHandler:@escaping(Any?,String?)->Void){
            do{
                guard message.frameInfo.isMainFrame,let view=message.webView,view.url?.standardizedFileURL==resource.standardizedFileURL,
                      let value=message.body as? [String:Any] else {throw Issue.invalid}
                if value["ready"] as? Bool==true {ready=true;update(view);replyHandler(true,nil);return}
                if value["transfer"] as? Bool==true {replyHandler(try files.receive(value),nil);return}
                guard let role=value["role"] as? String,let tool=value["tool"] as? String,let args=value["args"] as? [String:Any],
                      let paths=value["uploads"] as? [String] else {throw Issue.invalid}
                let selected=files.completed.filter{paths.contains($0.key)}
                guard selected.count==Set(paths).count else {throw Issue.invalid}
                try page.select(role,tool,args,selected,files)
                replyHandler(true,nil)
            }catch{replyHandler(nil,error.localizedDescription)}
        }
        func webView(_ view:WKWebView,decidePolicyFor action:WKNavigationAction,decisionHandler:@escaping(WKNavigationActionPolicy)->Void) {
            decisionHandler(action.request.url?.standardizedFileURL==resource.standardizedFileURL ? .allow:.cancel)
        }
    }
    func makeCoordinator()->Coordinator{Coordinator(self)}
    func makeUIView(context:Context)->WKWebView {
        let config=WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.userContentController.addScriptMessageHandler(context.coordinator,contentWorld:.page,name:"magsTools")
        let view=WKWebView(frame:.zero,configuration:config)
        view.navigationDelegate=context.coordinator
        view.uiDelegate=context.coordinator
        let file=context.coordinator.resource
        view.loadFileURL(file,allowingReadAccessTo:file)
        return view
    }
    func updateUIView(_ view:WKWebView,context:Context){context.coordinator.page=self;context.coordinator.update(view)}
    static func dismantleUIView(_ view:WKWebView,coordinator:Coordinator){
        view.configuration.userContentController.removeScriptMessageHandler(forName:"magsTools",contentWorld:.page)
    }
}
