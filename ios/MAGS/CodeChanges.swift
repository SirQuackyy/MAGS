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

struct ReviewThread {
    let scope,feed,revision:String
}

struct ShowCodeChanges: View {
    let file: CodeChange
    let files: [CodeChange]
    var review:ReviewThread?=nil
    @State private var open = false

    var body: some View {
        Button { open = true } label: {
            Label("Show code changes", systemImage: "chevron.left.forwardslash.chevron.right")
                .font(.subheadline.weight(.medium)).frame(minHeight: 40)
        }
        .buttonStyle(.borderless)
        .accessibilityHint(Text(file.path))
        .fullScreenCover(isPresented: $open) {
            CodeChangesScreen(files: files, initial: file,review:review)
        }
    }
}

struct CodeChangesScreen:View {
    let files:[CodeChange]
    let initial:CodeChange
    var review:ReviewThread?
    @State private var selected:CodeChange?
    @State private var commenting=false
    @AppStorage(PhoneView.wrap) private var wrap=true
    @AppStorage(PhoneView.appearance) private var appearance=PhoneAppearance.studio
    @Environment(\.dismiss) private var dismiss
    @Environment(\.verticalSizeClass) private var vertical
    private var file:CodeChange {selected ?? initial}
    private var index:Int {files.firstIndex(where:{$0.id==file.id}) ?? 0}
    var body:some View {
        VStack(spacing:0) {
            HStack {
                Button {dismiss()} label:{Label("Changes",systemImage:"chevron.left").frame(minHeight:44)}
                Spacer()
                Text("\(index+1) of \(files.count) files").font(.subheadline.bold())
                Spacer()
                Menu {
                    ForEach(files){row in Button(row.name){selected=row}}
                    Toggle("Wrap lines",isOn:$wrap)
                }label:{Image(systemName:"ellipsis.circle").font(.title2).frame(width:44,height:44)}.accessibilityLabel("Change file or display")
            }.padding(.horizontal,16)
            if vertical != .compact {
                VStack(alignment:.leading,spacing:4) {
                    Text(file.name).font(.title.bold()).lineLimit(2).truncationMode(.middle)
                    HStack {
                        Text((file.path as NSString).deletingLastPathComponent).foregroundStyle(Color.quiet).lineLimit(2).truncationMode(.head)
                        Spacer()
                        Button {wrap.toggle()}label:{Label("Wrap lines",systemImage:wrap ? "checkmark.square":"square").frame(minHeight:44)}.font(.subheadline)
                    }
                }.padding(.horizontal,20)
            }
            Divider()
            PatchWebView(file:file,wrap:wrap).id(file.id)
            if vertical != .compact {
                if review != nil {Button{commenting=true}label:{Label("Comment on change",systemImage:"bubble.left.and.text.bubble.right").frame(maxWidth:.infinity,minHeight:44,alignment:.leading)}.padding(.horizontal,20)}
                Divider()
                if index+1<files.count {
                    Button {selected=files[index+1]}label:{
                        HStack {
                            VStack(alignment:.leading,spacing:3) {
                                Text("Next file").font(.footnote).foregroundStyle(Color.quiet)
                                Label(files[index+1].name,systemImage:"doc").font(.headline).lineLimit(1).truncationMode(.middle)
                            }
                            Spacer();Image(systemName:"chevron.right")
                        }.frame(minHeight:52).contentShape(Rectangle())
                    }.buttonStyle(.plain).padding(.horizontal,20)
                }
                Button("Back to review"){dismiss()}.buttonStyle(EditorButton(primary:true)).padding(.horizontal,20).padding(.vertical,8)
            } else if review != nil {Button("Comment on change"){commenting=true}.frame(minHeight:44)}
        }.background(Color.chrome.ignoresSafeArea()).tint(.linkBlue)
            .preferredColorScheme(appearance.style(inspecting:true))
            .sheet(isPresented:$commenting){if let review {ChangeComments(file:file,review:review)}}
    }
}

private struct ChangeComments:View {
    let file:CodeChange
    let review:ReviewThread
    @EnvironmentObject private var studio:Studio
    @Environment(\.dismiss) private var dismiss
    @State private var rows:[ChangeComment]=[]
    @State private var text=""
    @State private var issue:String?
    @State private var busy=false
    @State private var id=UUID()
    @State private var deleting:ChangeComment?
    private var hash:String {Data([file.path,file.base,file.patch].joined(separator:"\0").utf8).digest}
    var body:some View {
        NavigationStack {
            List {
                Section {
                    Text(file.path).font(.headline).textSelection(.enabled)
                    Text("Review "+review.revision.prefix(10)).font(.caption.monospaced()).foregroundStyle(Color.quiet)
                } footer:{Text("Comments sync to your account for this exact change. They don’t approve it or start a task.")}
                if let issue {Text(issue).foregroundStyle(Color.caution);Button("Refresh"){Task{await update()}}}
                ForEach(rows){row in
                    VStack(alignment:.leading,spacing:6) {
                        Text(Date(timeIntervalSince1970:Double(row.created)/1000),style:.relative).font(.footnote).foregroundStyle(Color.quiet)
                        Text(row.body).textSelection(.enabled)
                    }.swipeActions {Button("Delete",role:.destructive){deleting=row}}
                }
                Section {
                    TextField("Add a comment",text:$text,axis:.vertical).lineLimit(3...10).disabled(busy)
                        .onChange(of:text){_,_ in id=UUID()}
                    if text.utf8.count>2000 {Text("Shorten the comment to 2,000 bytes.").foregroundStyle(Color.caution)}
                    Button("Post comment"){Task{await update(add:true)}}.buttonStyle(EditorButton(primary:true))
                        .disabled(busy || text.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty || text.utf8.count>2000)
                }
                if busy {ProgressView()}
            }.navigationTitle("Comments").navigationBarTitleDisplayMode(.inline)
                .toolbar{Button("Done"){dismiss()}.disabled(busy)}
                .task{await update()}.refreshable{await update()}
                .interactiveDismissDisabled(busy)
                .confirmationDialog("Delete this comment?",isPresented:Binding(get:{deleting != nil},set:{if !$0 {deleting=nil}}),presenting:deleting){row in
                    Button("Delete",role:.destructive){Task{await update(remove:row.id)}}
                }
        }
    }
    private func update(add:Bool=false,remove:UUID?=nil) async {
        guard !busy,studio.space?.scope==review.scope else{return}
        busy=true;defer{busy=false}
        do {
            let api=try await studio.client()
            guard studio.space?.scope==review.scope else{throw Issue.stale}
            let replies=try await api.reviewComments(scope:review.scope,feed:review.feed,revision:review.revision,change:hash,
                adding:add ? text:nil,id:add ? id:remove)
            guard studio.space?.scope==review.scope else{return}
            rows=replies;issue=nil
            if add {text="";id=UUID()}
        }catch Issue.conflict {issue="This review changed or its comment thread is full. Refresh and check the latest changes."}
        catch {issue="Couldn’t confirm comments. Check your connection and relay version."}
    }
}

private struct PatchWebView: UIViewRepresentable {
    let file: CodeChange
    let wrap:Bool
    final class Coordinator: NSObject, WKNavigationDelegate {
        let file: CodeChange
        var wrap:Bool
        init(_ file:CodeChange,_ wrap:Bool){self.file=file;self.wrap=wrap}
        func webView(_ view: WKWebView, decidePolicyFor action: WKNavigationAction,
                     decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
            decisionHandler(action.request.url?.absoluteString == "about:blank" && action.navigationType == .other ? .allow : .cancel)
        }
        func webView(_ view: WKWebView, didFinish navigation: WKNavigation!) {
            view.callAsyncJavaScript("window.showPatch(body, base, name);window.setWrapping(wrap);", arguments: [
                "body": file.patch, "base": file.base, "name": file.name,"wrap":wrap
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
    func makeCoordinator() -> Coordinator { Coordinator(file,wrap) }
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
    func updateUIView(_ view:WKWebView,context:Context) {
        guard context.coordinator.wrap != wrap else{return}
        context.coordinator.wrap=wrap
        view.callAsyncJavaScript("window.setWrapping?.(wrap)",arguments:["wrap":wrap],in:nil,in:.page,completionHandler:nil)
    }
    static func dismantleUIView(_ view: WKWebView, coordinator: Coordinator) {
        view.navigationDelegate = nil
        view.stopLoading()
    }
}
