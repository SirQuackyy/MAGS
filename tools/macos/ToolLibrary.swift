import AppKit
import WebKit

private enum LaunchError: Error { case unavailable }
private final class LibraryWindow: NSObject, NSApplicationDelegate, WKNavigationDelegate, WKScriptMessageHandler {
    let adapter = URL(fileURLWithPath: CommandLine.arguments[1])
    let folder = CommandLine.arguments[2]
    let parent = CommandLine.arguments[3]
    let file = URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("Resources/ToolLibrary.html").standardizedFileURL
    var window: NSWindow!
    var browser: WKWebView!
    var repoBridge:RepositoryBridge?
    var gitWindow:NSWindow?
    var workspace = ""
    var session = ""
    var busy = false
    var copy:[String:Any]?

    func applicationDidFinishLaunching(_ note: Notification) {
        if CommandLine.arguments.last=="repository" { openRepository();return }
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.userContentController.add(self, name:"magsTools")
        browser = WKWebView(frame:.zero,configuration:config)
        browser.navigationDelegate = self
        window = NSWindow(contentRect:NSRect(x:0,y:0,width:740,height:720),styleMask:[.titled,.closable,.resizable,.miniaturizable],backing:.buffered,defer:false)
        window.title = "MAGS · Tool library"
        window.contentView = browser
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps:true)
        browser.loadFileURL(file,allowingReadAccessTo:file)
    }
    func openRepository() {
        let resource=file.deletingLastPathComponent().appendingPathComponent("Repository.html")
        let bridge=RepositoryBridge(file:resource,query:{ [weak self] body in
            guard let self else { throw LaunchError.unavailable }
            var request:[String:Any]=["query":body]
            if !self.session.isEmpty { request["session"]=self.session }
            let result=try await self.call("repository",input:try JSONSerialization.data(withJSONObject:request))
            guard let obj=try JSONSerialization.jsonObject(with:result) as? [String:Any] else { throw LaunchError.unavailable }
            if body["action"] as? String=="info",let route=obj["session"] as? String { self.session=route }
            return obj
        },showGitHub:{ [weak self] url in
            guard let self else { return }
            let view=WKWebView()
            let win=NSWindow(contentRect:NSRect(x:0,y:0,width:960,height:720),styleMask:[.titled,.closable,.resizable],backing:.buffered,defer:false)
            win.isReleasedWhenClosed=false;win.title="GitHub · "+url.path;win.contentView=view;win.center();win.makeKeyAndOrderFront(nil)
            view.load(URLRequest(url:url));self.gitWindow=win
        },preview:{ url in
            let p=Process();p.executableURL=URL(fileURLWithPath:"/usr/bin/qlmanage");p.arguments=["-p",url.path];try? p.run()
        })
        repoBridge=bridge
        browser=bridge.makeView()
        window=NSWindow(contentRect:NSRect(x:0,y:0,width:860,height:720),styleMask:[.titled,.closable,.resizable,.miniaturizable],backing:.buffered,defer:false)
        window.title="MAGS · Repository";window.contentView=browser;window.center();window.makeKeyAndOrderFront(nil);NSApp.activate(ignoringOtherApps:true)
    }
    func applicationWillTerminate(_ notification:Notification) { repoBridge?.close() }
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
    func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
        decisionHandler(action.request.url?.standardizedFileURL == file ? .allow : .cancel)
    }
    func call(_ action:String, input:Data? = nil) async throws -> Data {
        let p = Process(), out = Pipe(), pipe = Pipe()
        p.executableURL = adapter
        p.arguments = ["--mags-session",action,folder,parent]
        p.standardOutput = out
        p.standardInput = pipe
        p.standardError = FileHandle.nullDevice
        try p.run()
        if let input { try pipe.fileHandleForWriting.write(contentsOf:input) }
        try pipe.fileHandleForWriting.close()
        let bytes = out.fileHandleForReading.readDataToEndOfFile()
        p.waitUntilExit()
        guard p.terminationStatus == 0, bytes.count <= 4_194_304 else { throw LaunchError.unavailable }
        return bytes
    }
    func show(_ text:String) {
        let alert=NSAlert()
        alert.messageText=text
        alert.beginSheetModal(for:window)
    }
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame, browser.url?.standardizedFileURL == file,
              let body=message.body as? [String:Any], !busy else { return }
        if let id=body["copyTask"] as? String,!session.isEmpty {
            guard id.utf8.count<=96 else {return}
            busy=true;copy=nil
            Task { @MainActor in
                defer { busy=false }
                do {
                    let input=try JSONSerialization.data(withJSONObject:["id":id,"session":session,"workspace":workspace])
                    let data=try await call("copy-task",input:input)
                    guard let draft=try JSONSerialization.jsonObject(with:data) as? [String:Any],
                          draft["id"] as? String==id,let head=draft["head"] as? String,let rev=draft["checkpoint"] as? Int,
                          let role=draft["role"] as? String,let tool=draft["tool"] as? String else {throw LaunchError.unavailable}
                    copy=["id":id,"head":head,"checkpoint":rev,"role":role,"tool":tool]
                    browser.callAsyncJavaScript("window.magsCopy(draft)",arguments:["draft":draft],in:nil,in:.page,completionHandler:nil)
                } catch {
                    show("Couldn’t verify these inputs. Use the current workflow or asset review for decisions. For other tasks, check your workspace and refresh.")
                }
            }
            return
        }
        if body["ready"] as? Bool == true || body["refreshJobs"] as? Bool == true {
            busy=true
            Task { @MainActor in
                defer { busy=false }
                do {
                    let bytes=try await call("directory")
                    guard let data=try JSONSerialization.jsonObject(with:bytes) as? [String:Any],
                          let rows=data["rows"] as? [[String:Any]], let space=data["workspace"] as? String,
                          let route=data["session"] as? String else { throw LaunchError.unavailable }
                    if body["refreshJobs"] as? Bool==true {
                        guard session==route,workspace==space else { throw LaunchError.unavailable }
                    }
                    workspace=space; session=route;window.title="MAGS · "+space+" · Tool library"
                    browser.callAsyncJavaScript("window.magsLoad(rows); window.magsHistory(jobs, workspace, refreshed)",arguments:["rows":rows,"jobs":data["history"] as? [[String:Any]] ?? [],"workspace":space,"refreshed":body["refreshJobs"] as? Bool==true],in:nil,in:.page,completionHandler:nil)
                } catch { show("Reconnect this project in MAGS, then reopen its tool library.") }
            }
            return
        }
        guard !workspace.isEmpty, let role=body["role"] as? String, let tool=body["tool"] as? String, let args=body["args"] as? [String:Any] else { return }
        let alert=NSAlert()
        alert.messageText="Queue "+tool+" in "+workspace+"?"
        var requestCopy:[String:Any]?
        if let id=body["copyID"] as? String {
            guard let copy,copy["id"] as? String==id,copy["role"] as? String==role,copy["tool"] as? String==tool else {show("Open the previous job again.");return}
            requestCopy=copy
        }
        alert.informativeText=requestCopy==nil ? "This can change project files and use credits." : "This creates a separate task. Check for existing output first. A paid provider can charge again."
        alert.addButton(withTitle:"Queue cloud task");alert.addButton(withTitle:"Cancel")
        busy=true
        alert.beginSheetModal(for:window) { reply in
            guard reply == .alertFirstButtonReturn else { self.busy=false;return }
            Task { @MainActor in
                defer { self.busy=false }
                do {
                    let input=tool=="codex" ? args["prompt"] as? String : String(decoding:try JSONSerialization.data(withJSONObject:args),as:UTF8.self)
                    guard let input else { throw LaunchError.unavailable }
                    var payload:[String:Any]=["action":role+"/"+tool,"input":input,"session":self.session,"workspace":self.workspace]
                    if let requestCopy {payload["copy"]=requestCopy}
                    let data=try JSONSerialization.data(withJSONObject:payload)
                    let result=try await self.call("submit",input:data)
                    guard String(decoding:result,as:UTF8.self).hasPrefix("MAGS_QUEUED ") else { throw LaunchError.unavailable }
                    self.show("Submitted. Follow the task in Studio.")
                } catch { self.show("The task could not be confirmed. Check Studio before retrying.") }
            }
        }
    }
}
@main private enum Main {
    @MainActor static func main() {
        guard (4...5).contains(CommandLine.arguments.count) else { exit(2) }
        let app=NSApplication.shared, delegate=LibraryWindow()
        app.delegate=delegate;app.setActivationPolicy(.regular)
        withExtendedLifetime(delegate) { app.run() }
    }
}
