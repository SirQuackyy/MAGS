import SwiftUI
import WebKit

/// A snapshot of verified text changes only. The viewer has no command bridge
/// or project access and cannot approve a proposal.
struct CodeChange: Identifiable {
    let path: String
    let patch: String
    let base: String
    var id: String { path }
    var name: String { (path as NSString).lastPathComponent }
}

struct ShowCodeChanges: View {
    let file: CodeChange
    let files: [CodeChange]
    @State private var open = false

    var body: some View {
        Button { open = true } label: {
            Label("Show code changes", systemImage: "chevron.left.forwardslash.chevron.right")
                .font(.subheadline.weight(.medium)).frame(minHeight: 40)
        }
        .buttonStyle(.borderless)
        .accessibilityHint(Text(file.path))
        .fullScreenCover(isPresented: $open) {
            CodeChangesScreen(files: files, initial: file)
        }
    }
}

private struct CodeChangesScreen: View {
    let files: [CodeChange]
    let initial: CodeChange
    @State private var selected: CodeChange?
    @Environment(\.dismiss) private var dismiss
    private var file: CodeChange { selected ?? initial }
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Button { dismiss() } label: {
                    Image(systemName: "chevron.left").font(.headline).frame(width: 44, height: 48)
                }.accessibilityLabel("Back to review")
                Menu {
                    ForEach(files) { option in
                        Button { selected = option } label: {
                            if option.id == file.id { Label(option.path, systemImage: "checkmark") }
                            else { Text(verbatim: option.path) }
                        }
                    }
                } label: {
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 5) {
                            Text(verbatim: file.name).font(.headline).foregroundStyle(.white).lineLimit(1)
                            if files.count > 1 { Image(systemName: "chevron.down").font(.caption.bold()) }
                        }
                        Text(verbatim: (file.path as NSString).deletingLastPathComponent)
                            .font(.caption).foregroundStyle(Color.quiet).lineLimit(1).truncationMode(.head)
                    }.frame(maxWidth: .infinity, alignment: .leading)
                }.accessibilityLabel("Changed files, " + file.name)
                if files.count > 1, let index = files.firstIndex(where: { $0.id == file.id }) {
                    Text("\(index + 1)/\(files.count)").monospacedDigit().font(.footnote)
                        .foregroundStyle(Color.quiet).fixedSize()
                    Button { selected = files[(index + 1) % files.count] } label: {
                        Image(systemName: "chevron.right").font(.headline).frame(width: 44, height: 48)
                    }.accessibilityLabel("Next file")
                }
            }.padding(.vertical, 5).padding(.trailing, files.count > 1 ? 0 : 14)
            Divider()
            PatchWebView(file: file).id(file.id)
        }
        .background(Color.chrome.ignoresSafeArea()).tint(.linkBlue).preferredColorScheme(.dark)
    }
}

private struct PatchWebView: UIViewRepresentable {
    let file: CodeChange
    final class Coordinator: NSObject, WKNavigationDelegate {
        let file: CodeChange
        init(_ file: CodeChange) { self.file = file }
        func webView(_ view: WKWebView, decidePolicyFor action: WKNavigationAction,
                     decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
            decisionHandler(action.request.url?.absoluteString == "about:blank" && action.navigationType == .other ? .allow : .cancel)
        }
        func webView(_ view: WKWebView, didFinish navigation: WKNavigation!) {
            view.callAsyncJavaScript("window.showPatch(body, base, name)", arguments: [
                "body": file.patch, "base": file.base, "name": file.name
            ], in: nil, in: .page) { [weak view] result in
                if case .failure = result, let view { self.fallback(view) }
            }
        }
        func fallback(_ view: WKWebView) {
            let text = UITextView(frame: view.bounds)
            text.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            text.isEditable = false
            text.font = .monospacedSystemFont(ofSize: 13, weight: .regular)
            text.text = "Original patch · Interactive preview unavailable\n\n" + file.patch
            view.addSubview(text)
        }
    }
    func makeCoordinator() -> Coordinator { Coordinator(file) }
    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        let web = WKWebView(frame: .zero, configuration: config)
        web.navigationDelegate = context.coordinator
        web.isOpaque = false
        web.backgroundColor = UIColor(Color.chrome)
        web.scrollView.contentInsetAdjustmentBehavior = .never
        web.scrollView.isScrollEnabled = false
        if let url = Bundle.main.url(forResource: "CodeDiff", withExtension: "html"),
           let html = try? String(contentsOf: url, encoding: .utf8) {
            web.loadHTMLString(html, baseURL: nil)
        } else { context.coordinator.fallback(web) }
        return web
    }
    func updateUIView(_ view: WKWebView, context: Context) {}
    static func dismantleUIView(_ view: WKWebView, coordinator: Coordinator) {
        view.navigationDelegate = nil
        view.stopLoading()
    }
}
