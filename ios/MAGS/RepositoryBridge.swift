import Foundation
import WebKit
import CryptoKit
#if os(iOS)
import UIKit
#else
import AppKit
#endif

@MainActor
final class RepositoryBridge: NSObject, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandlerWithReply, WKURLSchemeHandler {
    typealias Query = ([String:Any]) async throws -> [String:Any]
    let query: Query
    let showGitHub: (URL)->Void
    let preview: (URL)->Void
    let file: URL
    private var repository: String?
    private var directory: URL?
    init(file:URL, query:@escaping Query, showGitHub:@escaping (URL)->Void, preview:@escaping (URL)->Void) {
        self.file=file;self.query=query;self.showGitHub=showGitHub;self.preview=preview
    }
    // Every viewer owns a fresh, short-lived origin. Its requests can only read
    // the pinned asset, packaged decoder files and nearby model dependencies.
    private final class Asset {
        let request:[String:Any]
        let bytes:Data
        let path:String
        let head:String
        let entry:URL
        let audio:Bool
        var reads=0,transferred=0
        init(request:[String:Any],bytes:Data,path:String,head:String) throws {
            self.request=request;self.bytes=bytes;self.path=path;self.head=head
            let ext=(path as NSString).pathExtension.lowercased()
            audio=["mid","midi","ogg","oga","opus"].contains(ext)
            guard audio || ["glb","gltf","fbx","obj","stl","ply","dae","3mf","3ds"].contains(ext) else {throw CocoaError(.fileReadUnsupportedScheme)}
            let id=UUID().uuidString.lowercased()
            entry=URL(string:"mags-artifact://"+id+"/viewer/"+(audio ? "media.html":"index.html"))!
        }
        func allows(_ url:URL)->Bool {
            url.scheme=="mags-artifact" && url.host==entry.host && url.port==nil && url.user==nil && url.password==nil && url.query==nil
        }
    }
    private var asset:Asset?
    private var loading:[ObjectIdentifier:Task<Void,Never>]=[:]
    private func readVersion(_ base:[String:Any],head:String,charge:Asset?=nil) async throws -> Data {
        var bytes=Data(),digest:String?,size:Int?
        for page in 0..<8 {
            var request=base
            request["page"]=page
            try Task.checkCancellation()
            let part=try await query(request)
            guard part["commit"] as? String==head,let count=part["size"] as? Int,(0...16777216).contains(count),
                  let hash=part["digest"] as? String,let encoded=part["bytes"] as? String,
                  let chunk=Data(base64Encoded:encoded),chunk.count<=2097152,chunk.count+bytes.count<=count,
                  page==0 || (hash==digest && count==size) else {throw CocoaError(.fileReadCorruptFile)}
            if page==0,let charge {
                guard charge===asset,charge.transferred+count<=33554432 else {throw CocoaError(.fileReadTooLarge)}
                charge.transferred+=count
            }
            digest=hash;size=count;bytes.append(chunk)
            if bytes.count==count {break}
        }
        guard bytes.count==size,SHA256.hash(data:bytes).map({String(format:"%02x",$0)}).joined()==digest else {throw CocoaError(.fileReadCorruptFile)}
        return bytes
    }
    private func resource(_ request:URL,asset:Asset) async throws -> (Data,String) {
        guard asset.allows(request) else {throw CocoaError(.fileReadNoPermission)}
        let path=request.path(percentEncoded:false)
        let root=file.deletingLastPathComponent(),viewer=root.appendingPathComponent("AssetViewer")
        if request==asset.entry {
            let page=asset.audio ? viewer.appendingPathComponent("media.html"):root.appendingPathComponent("AssetModel.html")
            let doc=try String(contentsOf:page,encoding:.utf8)
            return (Data(doc.replacingOccurrences(of:"</body>",with:"<script src=\"./open.js\"></script></body>").utf8),"text/html")
        }
        if path=="/viewer/open.js" {
            let encoded=try JSONEncoder().encode(asset.path)
            let method=asset.audio ? "showMedia":"showModel"
            let script="window."+method+"("+String(decoding:encoded,as:UTF8.self)+").then(()=>parent.postMessage({magsViewer:document.body.dataset.ready||'complete'},'*'))"
            return (Data(script.utf8),"application/javascript")
        }
        if ["/viewer/model.js","/viewer/media.js","/viewer/draco/draco_wasm_wrapper.js","/viewer/draco/draco_decoder.wasm","/viewer/draco/draco_decoder.js"].contains(path) {
            return (try Data(contentsOf:viewer.appendingPathComponent(request.lastPathComponent)),path.hasSuffix(".wasm") ? "application/wasm":"application/javascript")
        }
        guard path.hasPrefix("/files/") else {throw CocoaError(.fileReadNoPermission)}
        let name=String(path.dropFirst(7)),ext=(name as NSString).pathExtension.lowercased()
        let types=["png":"image/png","jpg":"image/jpeg","jpeg":"image/jpeg","webp":"image/webp","gif":"image/gif","glb":"model/gltf-binary","gltf":"model/gltf+json","ogg":"audio/ogg","mid":"audio/midi","midi":"audio/midi"]
        let mime=types[ext] ?? "application/octet-stream"
        if name==asset.path {return (asset.bytes,mime)}
        let folder=asset.path.lastIndex(of:"/").map {String(asset.path[...$0])} ?? ""
        guard !asset.audio,name.hasPrefix(folder),name.count<=1000,
              !name.contains("\\"),!name.contains(":"),name.split(separator:"/",omittingEmptySubsequences:false).allSatisfy({!$0.isEmpty && !$0.hasPrefix(".")}),
              ["png","jpg","jpeg","tga","bmp","webp","gif","mtl","bin","ktx2","dds"].contains(ext),
              asset.reads<24,asset.transferred<33554432 else {throw CocoaError(.fileReadNoPermission)}
        asset.reads+=1
        var query=asset.request;query["path"]=name
        let data=try await readVersion(query,head:asset.head,charge:asset)
        return (data,mime)
    }
    func webView(_ view:WKWebView,start schemeTask:WKURLSchemeTask) {
        let key=ObjectIdentifier(schemeTask)
        loading[key]=Task { @MainActor in
            defer {loading[key]=nil}
            do {
                guard let asset,let url=schemeTask.request.url,schemeTask.request.httpMethod=="GET" else {throw CocoaError(.fileReadNoPermission)}
                let (bytes,mime)=try await resource(url,asset:asset)
                try Task.checkCancellation()
                guard asset===self.asset,let response=HTTPURLResponse(url:url,statusCode:200,httpVersion:"HTTP/1.1",headerFields:[
                    "Content-Type":mime,"Content-Length":String(bytes.count),"Cache-Control":"no-store","Access-Control-Allow-Origin":"*","X-Content-Type-Options":"nosniff"
                ]) else {throw CocoaError(.fileReadNoPermission)}
                schemeTask.didReceive(response)
                for start in stride(from:0,to:bytes.count,by:262144) {
                    try Task.checkCancellation()
                    schemeTask.didReceive(bytes.subdata(in:start..<min(bytes.count,start+262144)))
                    await Task.yield()
                }
                try Task.checkCancellation()
                schemeTask.didFinish()
            } catch {
                if !Task.isCancelled {schemeTask.didFailWithError(error)}
            }
        }
    }
    func webView(_ view:WKWebView,stop schemeTask:WKURLSchemeTask){loading.removeValue(forKey:ObjectIdentifier(schemeTask))?.cancel()}

    func makeView() -> WKWebView {
        let cfg=WKWebViewConfiguration()
        cfg.websiteDataStore = .nonPersistent()
        cfg.setURLSchemeHandler(self,forURLScheme:"mags-artifact")
        cfg.userContentController.addScriptMessageHandler(self, contentWorld:.page, name:"magsRepo")
        let view=WKWebView(frame:.zero,configuration:cfg)
        view.navigationDelegate=self
        view.uiDelegate=self
        view.loadFileURL(file,allowingReadAccessTo:file)
        return view
    }
    func webView(_ view:WKWebView,runJavaScriptConfirmPanelWithMessage message:String,initiatedByFrame frame:WKFrameInfo,completionHandler:@escaping (Bool)->Void) {
        guard frame.isMainFrame, view.url?.standardizedFileURL==file.standardizedFileURL else { completionHandler(false);return }
        #if os(iOS)
        guard var top=view.window?.rootViewController else { completionHandler(false);return }
        while let next=top.presentedViewController { top=next }
        let alert=UIAlertController(title:"Repository",message:message,preferredStyle:.alert)
        alert.addAction(UIAlertAction(title:"Cancel",style:.cancel){_ in completionHandler(false)})
        alert.addAction(UIAlertAction(title:"Continue",style:.default){_ in completionHandler(true)})
        top.present(alert,animated:true)
        #else
        guard let window=view.window else { completionHandler(false);return }
        let alert=NSAlert();alert.messageText=message;alert.addButton(withTitle:"Continue");alert.addButton(withTitle:"Cancel")
        alert.beginSheetModal(for:window){completionHandler($0 == .alertFirstButtonReturn)}
        #endif
    }
    func close() {
        asset=nil
        for item in loading.values { item.cancel() };loading.removeAll()
        if let directory { try? FileManager.default.removeItem(at:directory) }
        directory=nil
    }
    func webView(_ view:WKWebView, decidePolicyFor action:WKNavigationAction, decisionHandler:@escaping (WKNavigationActionPolicy)->Void) {
        let url=action.request.url
        let main=action.targetFrame?.isMainFrame==true && url?.standardizedFileURL==file.standardizedFileURL
        let embedded=action.targetFrame?.isMainFrame==false && asset != nil && url==asset?.entry
        decisionHandler(main || embedded ? .allow : .cancel)
    }
    func userContentController(_ controller:WKUserContentController,didReceive message:WKScriptMessage,replyHandler:@escaping(Any?,String?)->Void) {
        guard message.frameInfo.isMainFrame, message.webView?.url?.standardizedFileURL==file.standardizedFileURL,
              let body=message.body as? [String:Any],let action=body["action"] as? String else { replyHandler(nil,"Unknown repository request.");return }
        Task { @MainActor in
            do {
                if action=="github" {
                    guard let repository,repository.range(of:#"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$"#,options:.regularExpression) != nil,
                          let dest=body["destination"] as? String,["repository","pulls","pull"].contains(dest) else { throw CocoaError(.fileReadUnknown) }
                    var suffix=dest=="pulls" ? "/pulls":""
                    if dest=="pull" {
                        guard let number=body["number"] as? Int,(1...2147483647).contains(number) else {throw CocoaError(.fileReadUnknown)}
                        suffix="/pull/"+String(number)
                    }
                    guard let url=URL(string:"https://github.com/"+repository+suffix) else {throw CocoaError(.fileReadUnknown)}
                    showGitHub(url);replyHandler(true,nil);return
                }
                if action=="releaseViewer" {
                    if let id=body["url"] as? String,asset?.entry.absoluteString==id {asset=nil}
                    replyHandler(true,nil);return
                }
                if ["preview","previewRecovery","viewer","viewerRecovery"].contains(action) {
                    guard let path=body["path"] as? String,let commit=body["commit"] as? String,
                          let branch=body["branch"] as? String else { throw CocoaError(.fileReadUnknown) }
                    var request:[String:Any]=["action":"file","path":path,"commit":commit,"branch":branch]
                    if body["pull"] != nil {
                        guard let number=body["pull"] as? Int,(1...2147483647).contains(number),["preview","viewer"].contains(action) else {throw CocoaError(.fileReadUnknown)}
                        request["pull"]=number
                    }
                    if action=="previewRecovery" || action=="viewerRecovery" {
                        guard let job=body["job"] as? String,let version=body["revision"] as? Int,let side=body["side"] as? String,
                              let head=body["head"] as? String,head==commit else { throw CocoaError(.fileReadUnknown) }
                        request=["action":"recovery","op":"file","path":path,"head":head,"revision":version,"job":job,"side":side]
                    }
                    let bytes=try await readVersion(request,head:commit)
                    if action.hasPrefix("viewer") {
                        let surface=try Asset(request:request,bytes:bytes,path:path,head:commit)
                        asset=surface
                        replyHandler(["url":surface.entry.absoluteString,"size":bytes.count,"audio":surface.audio],nil);return
                    }
                    let digest=SHA256.hash(data:bytes).map({String(format:"%02x",$0)}).joined()
                    if directory==nil {
                        let dir=FileManager.default.temporaryDirectory.appendingPathComponent("mags-preview-"+UUID().uuidString,isDirectory:true)
                        try FileManager.default.createDirectory(at:dir,withIntermediateDirectories:false,attributes:[.posixPermissions:0o700]);directory=dir
                    }
                    let ext=(path as NSString).pathExtension.lowercased()
                    let name=digest+((ext.range(of:"^[a-z0-9]{1,15}$",options:.regularExpression) != nil) ? "."+ext : "")
                    let url=directory!.appendingPathComponent(name)
                    try bytes.write(to:url,options:.atomic);preview(url);replyHandler(true,nil);return
                }
                guard ["info","branch","edit","tree","file","history","compare","pulls","conflicts","conflict","resolve","recovery"].contains(action) else { throw CocoaError(.fileReadUnknown) }
                let result=try await query(body)
                if action=="info" { repository=result["repository"] as? String }
                replyHandler(result,nil)
            } catch { replyHandler(nil,error.localizedDescription) }
        }
    }
}

#if os(iOS)
import SwiftUI
import SafariServices
import QuickLook

struct RepositoryPanel: View {
    @EnvironmentObject var studio:Studio
    let scope:String
    var recoveryID:String?=nil
    var initialView:String="files"
    private struct Document:Identifiable { let id=UUID();let url:URL }
    @State private var document:Document?
    @State private var gitHub:Document?
    var body:some View {
        RepositoryWeb(scope:scope,recoveryID:recoveryID,initialView:initialView,studio:studio,showGitHub:{gitHub=Document(url:$0)},preview:{document=Document(url:$0)})
            .id(scope)
            .navigationTitle("Repository").navigationBarTitleDisplayMode(.inline)
            .sheet(item:$gitHub){RepositorySafari(url:$0.url)}
            .sheet(item:$document){RepositoryQuickLook(url:$0.url)}
    }
}
private struct RepositoryWeb:UIViewRepresentable {
    let scope:String
    let recoveryID:String?
    let initialView:String
    let studio:Studio
    let showGitHub:(URL)->Void
    let preview:(URL)->Void
    func makeCoordinator()->RepositoryBridge {
        RepositoryBridge(file:Bundle.main.url(forResource:"Repository",withExtension:"html")!,query:{ body in
            guard scope==studio.space?.scope else { throw Issue.stale }
            var reply=try await studio.client().repository(scope:scope,query:body)
            guard scope==studio.space?.scope else { throw Issue.stale }
            if body["action"] as? String=="info" {
                reply["workspace"]=studio.workspaceName
                reply["initialPhoneView"]=initialView
                if let recoveryID,let job=studio.snapshot.jobs[recoveryID],job.recovery?.scope==scope,job.recovery?.pending==true {
                    reply["openRecovery"]=["id":job.id,"revision":job.revision]
                }
            }
            if body["action"] as? String=="recovery",let op=body["op"] as? String,["apply","dismiss","resume"].contains(op) {
                Task { await studio.sync() }
            }
            return reply
        },showGitHub:showGitHub,preview:preview)
    }
    func makeUIView(context:Context)->WKWebView { context.coordinator.makeView() }
    func updateUIView(_ view:WKWebView,context:Context) {}
    static func dismantleUIView(_ view:WKWebView,coordinator:RepositoryBridge) { view.configuration.userContentController.removeScriptMessageHandler(forName:"magsRepo",contentWorld:.page);coordinator.close() }
}
private struct RepositorySafari:UIViewControllerRepresentable {
    let url:URL
    func makeUIViewController(context:Context)->SFSafariViewController { SFSafariViewController(url:url) }
    func updateUIViewController(_ view:SFSafariViewController,context:Context) {}
}
struct RepositoryQuickLook:UIViewControllerRepresentable {
    let url:URL
    final class Items:NSObject,QLPreviewControllerDataSource {
        let url:URL
        init(_ url:URL){self.url=url}
        func numberOfPreviewItems(in controller:QLPreviewController)->Int { 1 }
        func previewController(_ controller:QLPreviewController,previewItemAt index:Int)->QLPreviewItem { url as NSURL }
    }
    func makeCoordinator()->Items { Items(url) }
    func makeUIViewController(context:Context)->QLPreviewController { let view=QLPreviewController();view.dataSource=context.coordinator;return view }
    func updateUIViewController(_ view:QLPreviewController,context:Context) {}
}
#endif
