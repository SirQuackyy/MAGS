import SwiftUI
import WebKit
import UniformTypeIdentifiers

struct ArtifactModel:UIViewRepresentable {
    let item:ResultItem
    let url:URL
    let catalog:JobArtifacts
    let files:ArtifactFiles
    var audio = false
    func makeCoordinator()->Source { Source(self) }
    func makeUIView(context:Context)->WKWebView {
        let config=WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.setURLSchemeHandler(context.coordinator,forURLScheme:"mags-artifact")
        let view=WKWebView(frame:.zero,configuration:config)
        view.navigationDelegate=context.coordinator
        view.scrollView.isScrollEnabled=false
        view.load(URLRequest(url:context.coordinator.entry))
        return view
    }
    func updateUIView(_ view:WKWebView,context:Context){}
    static func dismantleUIView(_ view:WKWebView,coordinator:Source){view.stopLoading();coordinator.stop()}

    @MainActor final class Source:NSObject,WKURLSchemeHandler,WKNavigationDelegate {
        var entry:URL {URL(string:"mags-artifact://preview/viewer/"+(model.audio ? "media.html" : "index.html"))!}
        let model:ArtifactModel
        let primary:String
        var active:[ObjectIdentifier:Task<Void,Never>]=[:]
        init(_ model:ArtifactModel){
            self.model=model
            if case .project(let e)=model.item.source {primary=e.path} else {primary=model.url.lastPathComponent}
        }
        func stop(){for task in active.values{task.cancel()};active.removeAll()}
        func webView(_ view:WKWebView,decidePolicyFor action:WKNavigationAction,decisionHandler:@escaping(WKNavigationActionPolicy)->Void){
            decisionHandler(action.request.url==entry ? .allow:.cancel)
        }
        func webView(_ view:WKWebView,didFinish navigation:WKNavigation!){
            guard view.url==entry else {return}
            let method=model.audio ? "showMedia":"showModel"
            view.callAsyncJavaScript("await window[method](path)",arguments:["path":primary,"method":method],in:nil,in:.page){ outcome in
                if case .failure=outcome {
                    view.evaluateJavaScript("document.getElementById('status').textContent='Interactive preview could not start. Open File details or share the original.';document.body.dataset.ready='error';")
                }
            }
        }
        func webView(_ view:WKWebView,start schemeTask:WKURLSchemeTask){
            let id=ObjectIdentifier(schemeTask)
            active[id]=Task { @MainActor in
                defer {active[id]=nil}
                do{
                    guard let request=schemeTask.request.url,request.host=="preview",request.scheme=="mags-artifact" else {throw Issue.invalid}
                    let path=request.path(percentEncoded:false)
                    let target:URL
                    if path=="/viewer/index.html",let html=Bundle.main.url(forResource:"AssetModel",withExtension:"html"){target=html}
                    else if ["/viewer/model.js","/viewer/media.html","/viewer/media.js"].contains(path) || ["/viewer/draco/draco_wasm_wrapper.js","/viewer/draco/draco_decoder.wasm","/viewer/draco/draco_decoder.js"].contains(path){
                        guard let file=Bundle.main.url(forResource:(path as NSString).lastPathComponent,withExtension:nil,subdirectory:"AssetViewer") else {throw Issue.invalid}
                        target=file
                    } else {
                        guard path.hasPrefix("/files/") else {throw Issue.invalid}
                        let name=String(path.dropFirst(7))
                        if name==primary {target=model.url}
                        else {
                            guard let file=model.catalog.files[name] else {throw CocoaError(.fileNoSuchFile)}
                            target=try await model.files.url(ResultItem(id:name,name:(name as NSString).lastPathComponent,source:.project(file),detail:name),in:model.catalog)
                        }
                    }
                    try Task.checkCancellation()
                    let bytes=(try target.resourceValues(forKeys:[.fileSizeKey])).fileSize ?? 0
                    let mime=["js":"application/javascript","wasm":"application/wasm","html":"text/html","gltf":"model/gltf+json","glb":"model/gltf-binary"][target.pathExtension] ?? UTType(filenameExtension:target.pathExtension)?.preferredMIMEType ?? "application/octet-stream"
                    guard let response=HTTPURLResponse(url:request,statusCode:200,httpVersion:"HTTP/1.1",headerFields:["Content-Type":mime,"Content-Length":String(bytes),"Access-Control-Allow-Origin":"*","Cache-Control":"no-store"]) else {throw Issue.invalid}
                    schemeTask.didReceive(response)
                    let file=try FileHandle(forReadingFrom:target)
                    defer {try? file.close()}
                    while let part=try file.read(upToCount:256*1024),!part.isEmpty {
                        try Task.checkCancellation();schemeTask.didReceive(part);await Task.yield()
                    }
                    try Task.checkCancellation();schemeTask.didFinish()
                }catch{if !Task.isCancelled{schemeTask.didFailWithError(error)}}
            }
        }
        func webView(_ view:WKWebView,stop schemeTask:WKURLSchemeTask){active.removeValue(forKey:ObjectIdentifier(schemeTask))?.cancel()}
    }
}

