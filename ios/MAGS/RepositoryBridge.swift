import Foundation
import WebKit
import CryptoKit
#if os(iOS)
import UIKit
#else
import AppKit
#endif

@MainActor
final class RepositoryBridge: NSObject, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandlerWithReply {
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
    func makeView() -> WKWebView {
        let cfg=WKWebViewConfiguration()
        cfg.websiteDataStore = .nonPersistent()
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
        if let directory { try? FileManager.default.removeItem(at:directory) }
        directory=nil
    }
    func webView(_ view:WKWebView, decidePolicyFor action:WKNavigationAction, decisionHandler:@escaping (WKNavigationActionPolicy)->Void) {
        decisionHandler(action.request.url?.standardizedFileURL==file.standardizedFileURL ? .allow : .cancel)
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
                if action=="preview" || action=="previewRecovery" {
                    guard let path=body["path"] as? String,let commit=body["commit"] as? String,
                          let branch=body["branch"] as? String else { throw CocoaError(.fileReadUnknown) }
                    var request:[String:Any]=["action":"file","path":path,"commit":commit,"branch":branch]
                    if body["pull"] != nil {
                        guard let number=body["pull"] as? Int,(1...2147483647).contains(number),action=="preview" else {throw CocoaError(.fileReadUnknown)}
                        request["pull"]=number
                    }
                    if action=="previewRecovery" {
                        guard let job=body["job"] as? String,let version=body["revision"] as? Int,let side=body["side"] as? String,
                              let head=body["head"] as? String,head==commit else { throw CocoaError(.fileReadUnknown) }
                        request=["action":"recovery","op":"file","path":path,"head":head,"revision":version,"job":job,"side":side]
                    }
                    var bytes=Data(),digest=""
                    for page in 0..<8 {
                        request["page"]=page
                        let part=try await query(request)
                        guard part["commit"] as? String==commit,let size=part["size"] as? Int,size<=16777216,
                              let hash=part["digest"] as? String,let encoded=part["bytes"] as? String,
                              let chunk=Data(base64Encoded:encoded),page==0||hash==digest else { throw CocoaError(.fileReadCorruptFile) }
                        digest=hash;bytes.append(chunk)
                        if bytes.count==size { break }
                    }
                    guard SHA256.hash(data:bytes).map({String(format:"%02x",$0)}).joined()==digest else { throw CocoaError(.fileReadCorruptFile) }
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
    private struct Document:Identifiable { let id=UUID();let url:URL }
    @State private var document:Document?
    @State private var gitHub:Document?
    var body:some View {
        RepositoryWeb(scope:scope,recoveryID:recoveryID,studio:studio,showGitHub:{gitHub=Document(url:$0)},preview:{document=Document(url:$0)})
            .id(scope)
            .navigationTitle("Repository").navigationBarTitleDisplayMode(.inline)
            .sheet(item:$gitHub){RepositorySafari(url:$0.url)}
            .sheet(item:$document){RepositoryQuickLook(url:$0.url)}
    }
}
private struct RepositoryWeb:UIViewRepresentable {
    let scope:String
    let recoveryID:String?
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
