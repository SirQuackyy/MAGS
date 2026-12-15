import SwiftUI
import WebKit

struct WorkerToolLibrary: View {
    @EnvironmentObject var studio: Studio
    @State private var directory: Data?
    @State private var errorText: String?
    @State private var proposal: Draft?
    @State private var action = ""
    @State private var confirming = false
    @State private var loading = 0

    var body: some View {
        VStack {
            if let directory, let space = studio.space {
                ToolLibraryPage(directory: directory) { role, tool, args in
                    do {
                        guard let profile = studio.profile, studio.space?.scope == space.scope,
                              let values = try JSONSerialization.jsonObject(with: directory) as? [[String: Any]],
                              values.contains(where: { $0["role"] as? String == role && $0["tool"] as? String == tool && $0["available"] as? Bool == true }) else { throw Issue.stale }
                        let item = ProjectTool(role: role, tool: tool)
                        let input: String
                        if item.codex {
                            guard let prompt = args["prompt"] as? String else { throw Issue.invalid }
                            input = prompt
                        } else {
                            input = String(decoding: try JSONSerialization.data(withJSONObject: args), as: UTF8.self)
                        }
                        proposal = try item.draft(input: input, space: space, commit: profile.commit)
                        action = tool.replacingOccurrences(of: "_", with: " ")
                        confirming = true
                    } catch { errorText = error.localizedDescription }
                }
            } else if errorText == nil { ProgressView("Loading tool directory…") }
            if let errorText { Text(errorText).font(.callout).padding().textSelection(.enabled) }
        }
        .navigationTitle("Tool library")
        .toolbar { Button("Refresh") { loading += 1 } }
        .task(id: loading) {
            do {
                let api = try await studio.client()
                directory = try await api.toolDirectory()
                errorText = nil
            } catch { errorText = error.localizedDescription }
        }
        .confirmationDialog("Queue "+action+" in "+studio.workspaceName+"? This can change project files and use credits.", isPresented: $confirming, titleVisibility: .visible) {
            Button("Queue cloud task") {
                guard let draft = proposal else { return }
                proposal = nil
                Task {
                    do {
                        try await studio.submitTask(draft)
                        errorText = studio.snapshot.outbox.contains(where: { $0.id == draft.id }) ? "Waiting for delivery. Check Sync." : "Submitted. Follow this task in Studio."
                    } catch { errorText = error.localizedDescription }
                }
            }
        }
    }
}

private struct ToolLibraryPage: UIViewRepresentable {
    let directory: Data
    let select: (String, String, [String: Any]) -> Void
    class Coordinator: NSObject, WKScriptMessageHandler, WKNavigationDelegate {
        var page: ToolLibraryPage
        var ready = false
        var displayed: Data?
        init(_ page: ToolLibraryPage) { self.page = page }
        func update(_ view: WKWebView) {
            guard ready, displayed != page.directory,
                  let rows = try? JSONSerialization.jsonObject(with: page.directory) else { return }
            displayed = page.directory
            view.callAsyncJavaScript("window.magsLoad(rows)", arguments: ["rows": rows], in: nil, in: .page, completionHandler: nil)
        }
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            guard message.frameInfo.isMainFrame, let view = message.webView, view.url == Bundle.main.url(forResource:"ToolLibrary",withExtension:"html"),
                  let value = message.body as? [String: Any] else { return }
            if value["ready"] as? Bool == true { ready = true; update(view); return }
            if let role = value["role"] as? String, let tool = value["tool"] as? String, let args = value["args"] as? [String: Any] {
                page.select(role, tool, args)
            }
        }
        func webView(_ view: WKWebView, decidePolicyFor action: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
            decisionHandler(action.request.url == Bundle.main.url(forResource:"ToolLibrary",withExtension:"html") ? .allow : .cancel)
        }
    }
    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.userContentController.add(context.coordinator, name:"magsTools")
        let view = WKWebView(frame: .zero, configuration: config)
        view.navigationDelegate = context.coordinator
        if let url = Bundle.main.url(forResource:"ToolLibrary",withExtension:"html") { view.loadFileURL(url,allowingReadAccessTo:url) }
        return view
    }
    func updateUIView(_ view: WKWebView, context: Context) { context.coordinator.page = self; context.coordinator.update(view) }
    static func dismantleUIView(_ view: WKWebView, coordinator: Coordinator) { view.configuration.userContentController.removeScriptMessageHandler(forName:"magsTools") }
}
