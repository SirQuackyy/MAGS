import SwiftUI

private extension String {
    func containsSearch(_ text:String) -> Bool {
        text.split(whereSeparator:\.isWhitespace).allSatisfy{localizedCaseInsensitiveContains(String($0))}
    }
}

struct AssetOffer:Identifiable {
    let device:DesktopDevice
    let session:String
    let asset:MacAsset
    let detail:MacAsset.Detail
    var id:String { device.feed+"/"+asset.id+"/"+asset.digest }
    var title:String {detail.assetId ?? (detail.files[0].path as NSString).lastPathComponent}
}

extension Studio {
    var assetOffers:[AssetOffer] {
        devices.flatMap { mac -> [AssetOffer] in
            guard mac.online,mac.supportsReview,let session=mac.session,let assets=mac.assets,assets.valid else{return []}
            return assets.items.compactMap { asset in
                guard let detail=asset.detail else {return nil}
                return AssetOffer(device:mac,session:session,asset:asset,detail:detail)
            }
        }.sorted { $0.device.ready && !$1.device.ready }
    }
    var openRequests:[RequestRecord] {requests.filter{$0.scope==space?.scope && $0.uncertain}}
    func refreshWorkspace() async {
        await sync()
        async let mac:Void=pollDesktops()
        await refreshReviewIndex()
        await mac
    }
}

struct AssetLead:View {
    let offer:AssetOffer
    let scope:String
    @EnvironmentObject private var studio:Studio
    @AppStorage(PhoneView.previews) private var previews=true
    @State private var preview:Workspace?
    @State private var entry:Entry?
    var compact=false
    var body:some View {
        NavigationLink {
            MacAssetReview(feed:offer.device.feed,scope:scope,session:offer.session,asset:offer.asset,detail:offer.detail)
        } label:{
            if compact {
                RunProgressLabel(title:offer.title,detail:"Asset · Revision \(offer.detail.revision)",progress:nil,symbol:"clock")
            } else {
                VStack(alignment:.leading,spacing:10) {
                    Label(offer.device.ready ? "Needs review":"Waiting for Mac",systemImage:"clock")
                        .foregroundStyle(Color.caution).font(.headline)
                    if previews,let preview,let entry {
                        ProjectThumbnail(entry:entry,base:preview,owningScope:scope)
                            .aspectRatio(1.72,contentMode:.fit).clipShape(RoundedRectangle(cornerRadius:12))
                    }
                    Text(offer.title).font(.title2.bold())
                    Text("Revision \(offer.detail.revision) · "+studio.shortDeviceName(offer.device.feed))
                        .foregroundStyle(Color.quiet).font(.body)
                    PrimaryLinkLabel(title:"Review asset").padding(.top,4)
                }.multilineTextAlignment(.leading).contentShape(Rectangle())
            }
        }.buttonStyle(.plain)
            .task(id:offer.id+String(previews)) {
                entry=nil;preview=nil
                guard previews,!compact,studio.space?.scope==scope,
                      let tree=try? offer.detail.treeName(project:studio.workspaceName),
                      let space=try? await studio.client().workspace(named:tree),
                      let files=try? offer.detail.matchingFiles(in:space),!Task.isCancelled,
                      studio.space?.scope==scope,studio.assetOffers.contains(where:{$0.id==offer.id})
                else{return}
                preview=space
                entry=files.first(where:ProjectThumbnail.canLoad) ?? files.first(where:ProjectThumbnail.mesh) ?? files.first
            }
    }
}

struct PrimaryLinkLabel:View {
    let title:String
    var body:some View {
        HStack {Text(title).font(.headline);Spacer();Image(systemName:"arrow.right")}
            .foregroundStyle(Color.actionText).padding(.horizontal,16).padding(.vertical,8)
            .frame(minHeight:48).background(Color.blueAction,in:RoundedRectangle(cornerRadius:10))
    }
}

struct ProjectInbox:View {
    @EnvironmentObject private var studio:Studio
    @EnvironmentObject private var editor:EditorSession
    @AppStorage(PhoneView.previews) private var previews=true
    private var summary:ReviewSummary {studio.reviewSummary}
    private var known:Bool {studio.deviceCheck != nil && studio.verifiedReviews != nil && !studio.deviceError && studio.note==nil && studio.reviewError==nil}
    var body:some View {
        ScrollView {
            LazyVStack(alignment:.leading,spacing:14) {
                WorkspaceTitle(title:"Inbox") { ViewOptionsButton() }
                if !known || !studio.openRequests.isEmpty || studio.requestError != nil {
                    NavigationLink {Connections()} label:{
                        Label(studio.requestError ?? studio.note ?? studio.reviewError ?? (studio.deviceError ? "Check Mac connection" :
                            !studio.openRequests.isEmpty ? "Check request receipt":"Checking for updates…"),
                            systemImage:"arrow.triangle.2.circlepath.icloud").frame(minHeight:44)
                    }
                }
                if let base=studio.space,let first=studio.assetOffers.first {
                    AssetLead(offer:first,scope:base.scope).id(first.id)
                } else if let plan=plan,let base=studio.space,let card=plan.1.plan {
                    NavigationLink {
                        PlanInspector(run:plan.1,plan:card,feed:plan.0,scope:base.scope)
                    } label:{
                        VStack(alignment:.leading,spacing:12) {
                            Label("Plan ready",systemImage:"list.number").foregroundStyle(Color.caution).font(.headline)
                            Text(plan.1.displayTitle).font(.title2.bold())
                            Text(card.card.summary).lineLimit(4)
                            Text("\(card.card.tasks.count) tasks · "+studio.shortDeviceName(plan.0)).foregroundStyle(Color.quiet)
                            PrimaryLinkLabel(title:"Review plan")
                        }.multilineTextAlignment(.leading)
                    }.buttonStyle(.plain)
                } else if let flow=studio.verifiedReviews?.cloud.first(where:{$0.value.needsReview}) {
                    NavigationLink {WorkflowDetail(flow:flow).workInspector()} label:{
                        VStack(alignment:.leading,spacing:12) {
                            Label(flow.value.stateLabel,systemImage:"clock").font(.headline).foregroundStyle(Color.caution)
                            if previews,let base=studio.space,let entry=flow.cover(in:base) {
                                ProjectThumbnail(entry:entry,base:base).aspectRatio(1.75,contentMode:.fit).clipShape(RoundedRectangle(cornerRadius:12))
                            }
                            Text(flow.value.blueprint.title).font(.title2.bold())
                            Text(flow.value.blueprint.summary).lineLimit(4)
                            PrimaryLinkLabel(title:"Review run")
                        }.multilineTextAlignment(.leading)
                    }.buttonStyle(.plain)
                } else if let job=studio.ready.first {
                    NavigationLink {Detail(id:job.id).workInspector()} label:{
                        VStack(alignment:.leading,spacing:12) {
                            Label("Needs review",systemImage:"clock").foregroundStyle(Color.caution).font(.headline)
                            ServiceJobTitle(job:job).font(.title2.bold())
                            PrimaryLinkLabel(title:"Review job")
                        }
                    }.buttonStyle(.plain)
                } else if summary.total==0 && known {
                    Label("You’re caught up",systemImage:"checkmark.circle").font(.title2.bold())
                    Text("New plans, assets and merge requests will appear here.").foregroundStyle(Color.quiet)
                }
                if summary.total > (featured ? 1:0) {
                    NavigationLink {ReviewCenter()} label:{
                        RunProgressLabel(title:"Review all decisions",detail:counts,progress:nil,symbol:"checklist")
                    }.buttonStyle(.plain)
                }
                HStack {
                    Text("Running").font(.title2.bold());Spacer()
                    Button("All runs"){editor.runsReset=UUID();editor.tab = .workflows}.font(.headline).frame(minHeight:44)
                }.padding(.top,6)
                ActiveRows()
                Divider()
                NavigationLink { ReviewCenter() } label:{Label("Decisions & history",systemImage:"clock.arrow.circlepath").frame(minHeight:44)}
                NavigationLink { Connections() } label:{Label("Connections",systemImage:"desktopcomputer").frame(minHeight:44)}
            }.padding(.horizontal,20).padding(.vertical,10)
        }.background(Color.ink).refreshable {await studio.refreshWorkspace()}
    }
    private var plan:(String,DesktopActivity.Run)? {
        for source in studio.verifiedReviews?.desktop ?? [] {
            if let row=source.items.first(where:{$0.gate=="awaiting-approval" && $0.plan != nil}) {return(source.feed,row)}
        }
        return nil
    }
    private var featured:Bool {
        !studio.assetOffers.isEmpty || plan != nil || studio.verifiedReviews?.cloud.contains(where:{$0.value.needsReview})==true || !studio.ready.isEmpty
    }
    private var counts:String {
        [summary.phone>0 ? "\(summary.phone) on iPhone":nil,summary.waiting>0 ? "\(summary.waiting) waiting":nil,summary.mac>0 ? "\(summary.mac) on Mac":nil].compactMap{$0}.joined(separator:" · ")
    }
}

private struct ActiveRows:View {
    @EnvironmentObject private var s:Studio
    var body:some View {
        VStack(spacing:0) {
            let flows=(s.verifiedReviews?.cloud ?? []).filter{!$0.removable && !$0.value.needsReview && $0.value.gate != "failed"}
            let represented=Set((s.verifiedReviews?.cloud ?? []).map(\.id))
            let jobs=s.jobs.filter{!represented.contains($0.id) && ["running","queued"].contains($0.state)}
            ForEach(s.runningDesktops) { item in
                NavigationLink {LiveRunView(initial:item.row)} label:{DesktopRunLabel(item:item)}.buttonStyle(.plain)
                Divider()
            }
            ForEach(flows) {flow in
                NavigationLink {WorkflowDetail(flow:flow).workInspector()} label:{CloudProgressLabel(flow:flow,bars:false)}.buttonStyle(.plain)
                Divider()
            }
            ForEach(jobs) {job in
                NavigationLink {Detail(id:job.id).workInspector()} label:{
                    RunProgressLabel(title:job.title,detail:"Cloud · "+job.statusLabel,progress:nil,symbol:"icloud")
                }.buttonStyle(.plain)
                Divider()
            }
            if s.runningDesktops.isEmpty && flows.isEmpty && jobs.isEmpty {
                if s.confirmedDesktopCount==0 || s.hasMacUpdates {
                    Text(s.confirmedDesktopCount==0 ? "No work in progress":"No running tasks reported").foregroundStyle(Color.quiet).frame(maxWidth:.infinity,alignment:.leading)
                } else {NavigationLink {RunsHome()} label:{Label(s.liveFailure ?? "Check latest activity",systemImage:"clock")}}
            }
        }
    }
}

struct RunsHome:View {
    @EnvironmentObject private var studio:Studio
    @State private var filter:RunGroup?
    @State private var search=""
    @State private var backlogCount:Int?
    @State private var showingBacklog=false
    init(initial:RunGroup?=nil) { _filter=State(initialValue:initial) }
    private var query:String {search.trimmingCharacters(in:.whitespacesAndNewlines)}
    private var selection:Binding<Int> {
        Binding(get:{filter.flatMap{RunGroup.allCases.firstIndex(of:$0)}.map{$0+1} ?? 0},
                set:{filter=$0==0 ? nil:RunGroup.allCases[$0-1]})
    }
    private var visible:[RunEntry] {
        let reviews=studio.verifiedReviews
        let live=loaded ? runs : studio.liveIndex?.runs ?? []
        let desktops=studio.liveIndex?.currentDesktopRuns(devices:studio.devices,candidates:live) ?? []
        let cloud=live.filter{$0.origin == .cloud}
        let entries=RunEntry.entries(desktops:reviews?.desktop ?? [],flows:reviews?.cloud ?? [],jobs:studio.jobs,live:desktops+cloud)
        return entries.filter { entry in
            guard filter==nil || entry.group==filter else{return false}
            if query.isEmpty {return true}
            if case .desktop(let item,_)=entry.source {return entry.matches(query,device:studio.desktopName(item.feed))}
            return entry.matches(query,device:"Cloud")
        }
    }
    var body:some View {
        let entries=visible
        let sections=Dictionary(grouping:entries,by:\.group)
        return List {
            Section {
                VStack(alignment:.leading,spacing:7) {
                    WorkspaceTitle(title:"Runs") {
                        Button {showingBacklog=true} label:{
                            Text(backlogCount.map{$0>0 ? "Backlog (\($0))":"Backlog"} ?? "Backlog")
                                .font(.headline).frame(minHeight:44)
                        }.buttonStyle(.borderless).foregroundStyle(Color.linkBlue).accessibilityIdentifier("runs.backlog")
                        ViewOptionsButton().buttonStyle(.plain).foregroundStyle(Color.linkBlue)
                    }
                    LookupField(label:"Find a run or computer",query:$search).buttonStyle(.plain)
                    EditorStrip(labels:["All"]+RunGroup.allCases.map(\.rawValue),index:selection)
                    Divider()
                }.listRowInsets(EdgeInsets()).listRowBackground(Color.ink).listRowSeparator(.hidden)
            }
            status
            if entries.isEmpty {empty}
            ForEach(RunGroup.allCases,id:\.self) { group in
                if let matches=sections[group] {
                    Section {
                        ForEach(matches) { item in
                            RunLink(entry:item)
                        }
                    } header:{
                        HStack {
                            Text(group.heading).font(.title3.bold()).foregroundStyle(Color.primary)
                            Text(String(matches.count)).font(.subheadline.monospacedDigit()).foregroundStyle(Color.quiet)
                        }.textCase(nil).accessibilityElement(children:.combine)
                        .listRowInsets(EdgeInsets(top:4,leading:0,bottom:7,trailing:0))
                    }.listRowBackground(Color.panel)
                }
            }
            if next != nil {
                Button {Task {await more()}} label:{
                    if loading {ProgressView("Loading more runs…")}
                    else {Label("Load more runs",systemImage:"arrow.down.circle")}
                }.disabled(loading)
            }
            if query.isEmpty && (filter==nil || filter == .issues) {
                if studio.devices.contains(where:{!($0.pickups ?? []).isEmpty}) {
                    NavigationLink {InterruptedTasks(source:nil)} label:{Label("Recover interrupted tasks",systemImage:"icloud.and.arrow.up")}
                }
                JobRecoveryLink()
            }
            if query.isEmpty && filter == .review && studio.reviewSummary.total>0 {
                NavigationLink { ReviewCenter() } label:{Label("All project decisions",systemImage:"tray")}
            }
        }
        .listStyle(.insetGrouped).listSectionSpacing(14).contentMargins(.top,8,for:.scrollContent)
        .scrollContentBackground(.hidden).background(Color.ink)
        .navigationBarTitleDisplayMode(.inline).scrollDismissesKeyboard(.interactively)
        .navigationDestination(isPresented:$showingBacklog){BacklogView()}
        .refreshable {await studio.refreshWorkspace();await studio.pollWorkflows();await loadBacklog()}
        .onReceive(studio.$liveIndex) { page in
            if let page {show(page)}
            else {generation=UUID();runs=[];loaded=false;revision=nil;next=nil;note=nil;loading=false}
        }
        .task(id:(studio.space?.scope ?? "")+(studio.space?.head.digest ?? "")) {
            await studio.refreshReviewIndex()
            if studio.liveIndex==nil && !Task.isCancelled {await studio.pollWorkflows()}
            await loadBacklog()
        }
    }
    @ViewBuilder private var status:some View {
        if let warning=note ?? studio.liveFailure ?? studio.reviewError ?? studio.note ?? studio.limitMessage {
            Label(warning,systemImage:"exclamationmark.triangle").font(.callout).foregroundStyle(Color.caution)
        } else if studio.verifiedReviews==nil || !loaded {
            ProgressView("Checking for runs…")
        } else if studio.hasMacUpdates,let checked=studio.liveChecked {
            NavigationLink {Connections()} label:{
                HStack {
                    Label("Mac connected",systemImage:"waveform").foregroundStyle(Color.signal)
                    Spacer()
                    Text("Checked \(checked,style:.relative) ago").foregroundStyle(Color.quiet)
                }.font(.subheadline)
            }
        } else if !studio.devices.isEmpty || studio.deviceError || !studio.desktopProgress.isEmpty {
            NavigationLink {Connections()} label:{
                Label(studio.deviceError ? "Can’t reach Mac service" :
                        studio.deviceCheck==nil ? "Checking Mac connection…" :
                        studio.onlineFeeds.isEmpty ? "Mac offline · Showing saved runs" : "Mac connected · Checking activity…",
                      systemImage:"clock").font(.subheadline).foregroundStyle(Color.caution)
            }
        }
    }
    @ViewBuilder private var empty:some View {
        if !query.isEmpty {
            VStack(alignment:.leading,spacing:10) {
                Text("No matching runs").font(.headline)
                if filter != nil { Button("Search all runs"){filter=nil}.buttonStyle(.borderless) }
                else { Text("Try another title, status or computer.").foregroundStyle(Color.quiet) }
            }
        } else if loaded && studio.verifiedReviews != nil && next==nil && studio.liveFailure==nil && studio.reviewError==nil && (studio.confirmedDesktopCount != nil || studio.hasMacUpdates) {
            if (filter==nil || filter == .active) && (studio.confirmedDesktopCount ?? 0)>0 {
                Label("Waiting for running tasks to sync",systemImage:"clock")
            } else {
                let title:String = switch filter {
                case .active:"No active runs"
                case .review:"No runs need review"
                case .issues:"No runs need attention"
                case .history:"No finished runs yet"
                case nil:"No runs yet"
                }
                Text(title).foregroundStyle(Color.quiet).frame(maxWidth:.infinity,minHeight:60)
            }
        }
    }
    private func loadBacklog() async {
        backlogCount=nil
        guard let base=studio.space,let items=try? await studio.client().sharedBacklog(in:base),
              !Task.isCancelled,studio.space?.head==base.head,studio.space?.scope==base.scope else{return}
        backlogCount=items.items.count
    }
    @State private var runs:[LiveRun]=[]
    @State private var note:String?
    @State private var loaded=false
    @State private var next:LiveIndex.Cursor?
    @State private var revision:String?
    @State private var loading=false
    @State private var generation=UUID()

    private func show(_ page:LiveIndex) {
        if loaded,let key=page.revision,key==revision {return}
        generation=UUID()
        loading=false
        runs=page.runs
        loaded=true
        revision=page.revision
        next=page.next
        note=nil
    }

    private func more() async {
        guard let cursor=next,let scope=studio.space?.scope,cursor.scope==scope,!loading else{return}
        let token=generation
        loading=true
        defer {if token==generation {loading=false}}
        do {
            let raw=try await studio.client().repository(scope:scope,query:["action":"live","cursor":cursor.query])
            let page=try LiveIndex.parse(raw,scope:scope,after:cursor)
            guard !Task.isCancelled,studio.space?.scope==scope,generation==token,next==cursor else{return}
            let combined=runs+page.runs
            guard Set(combined.map(\.id)).count==combined.count,
                  let total=page.total,combined.count<=total,(combined.count<total)==(page.next != nil)
                  else {throw Issue.invalid}
            runs=combined
            next=page.next
            note=nil
        } catch Issue.stale {
            if generation==token,studio.space?.scope==scope {
                note="Activity changed. Refreshing the list…"
                await studio.pollWorkflows()
            }
        } catch {
            if generation==token {note=error.localizedDescription}
        }
    }
}

private struct RunLink:View {
    @EnvironmentObject private var studio:Studio
    let entry:RunEntry
    var body:some View {
        NavigationLink {destination} label:{RunLine(entry:entry)}
            .accessibilityIdentifier("runs.item."+entry.id)
    }
    @ViewBuilder private var destination:some View {
        switch entry.source {
        case .desktop(let item,let saved):
            if entry.group == .review,let run=saved,let plan=run.plan,let scope=studio.space?.scope {
                PlanInspector(run:run,plan:plan,feed:item.feed,scope:scope)
            } else {LiveRunView(initial:item.row)}
        case .cloud(let flow):WorkflowDetail(flow:flow,liveRun:entry.stream).workInspector()
        case .job(let job):Detail(id:job.id,liveRun:entry.stream).workInspector()
        case .stream(let run):LiveRunView(initial:run)
        }
    }
}

// Every source uses the same hierarchy. Only verified counts get a progress bar.
private struct RunLine:View {
    let entry:RunEntry
    @EnvironmentObject private var studio:Studio
    @AppStorage(PhoneView.density) private var density=ListDensity.standard
    @AppStorage(PhoneView.previews) private var previews=true
    private var tasks:(loaded:Int,done:Int,total:Int?) {
        let graph:TaskGraphProgress
        switch entry.source {
        case .desktop(let item,let saved):
            let checkpoint=studio.workflowSources.canJoinCheckpoint(item.row) ? saved:nil
            graph=TaskGraphPreview(item.row,checkpoint:checkpoint).progress
        case .cloud(let flow):
            let steps=flow.value.execution?.tasks ?? []
            return (steps.count,steps.filter{$0.state=="done"}.count,steps.count)
        case .stream(let run):graph=TaskGraphProgress(nodes:run.nodes ?? [])
        case .job:graph=TaskGraphProgress(nodes:entry.stream?.nodes ?? [])
        }
        return (graph.loaded,graph.done,graph.total)
    }
    private var symbol:String {
        switch entry.group {
        case .active:return entry.status=="Running" ? "waveform":"clock"
        case .review:return "checklist"
        case .issues:return "exclamationmark.triangle"
        case .history:return "clock.arrow.circlepath"
        }
    }
    private var tint:Color {
        switch entry.group {
        case .active:return entry.status=="Running" ? .signal:.linkBlue
        case .review:return .caution
        case .issues:return .caution
        case .history:return .quiet
        }
    }
    private var device:String? {if case .desktop(let item,_)=entry.source {return item.feed};return nil}
    private var stamp:Int64? {
        switch entry.source {
        case .desktop(let item,_):return item.row.stamp
        case .stream(let row):return row.stamp
        case .job(let job):return entry.stream?.stamp ?? job.submittedAt
        case .cloud:return entry.stream?.stamp
        }
    }
    private var offline:Bool {device.map{!studio.onlineFeeds.contains($0)} ?? false}
    private var stale:Bool {
        guard case .desktop(let item,_)=entry.source else{return false}
        return !studio.hasUpdate(for:item)
    }
    private var state:some View {
        let label=stale && entry.group == .active ? "Last seen · "+entry.status : entry.status
        return HStack(spacing:6) {
            Image(systemName:stale ? "clock":symbol).accessibilityHidden(true)
            Text(label).fontWeight(.medium)
        }.foregroundStyle(stale ? Color.quiet:tint)
    }
    @ViewBuilder private var count:some View {
        let progress=tasks
        if let total=progress.total,total>0 {
            Text("\(progress.done) of \(total) tasks complete")
        } else if progress.loaded>0 {
            Text("\(progress.loaded) loaded · \(progress.done) complete")
        } else if case .desktop(_,let saved)=entry.source,let plan=saved?.plan {
            Text("\(plan.card.tasks.count) planned tasks")
        } else if case .cloud(let flow)=entry.source,!flow.value.blueprint.tasks.isEmpty {
            Text("\(flow.value.blueprint.tasks.count) planned tasks")
        }
    }
    var body:some View {
        let progress=tasks
        HStack(spacing:12) {
            if previews,case .cloud(let flow)=entry.source,let base=studio.space,let cover=flow.cover(in:base) {
                ProjectThumbnail(entry:cover,base:base).frame(width:62,height:62).clipShape(RoundedRectangle(cornerRadius:7))
            }
            VStack(alignment:.leading,spacing:7) {
                Text(entry.title).font(.headline).fixedSize(horizontal:false,vertical:true)
                ViewThatFits(in:.horizontal) {
                    HStack {state.fixedSize();Spacer(minLength:6);count.fixedSize()}
                    VStack(alignment:.leading) {state;count}
                }.fixedSize(horizontal:false,vertical:true).font(.subheadline).monospacedDigit().foregroundStyle(Color.quiet)
                if let total=progress.total,total>0 {
                    ProgressView(value:Double(progress.done),total:Double(total)).tint(stale ? Color.quiet:tint).accessibilityHidden(true)
                }
                if case .job(let job)=entry.source,let hint=job.guidance,entry.group != .history {
                    Text(hint).font(.footnote).foregroundStyle(Color.quiet).lineLimit(2)
                }
                if case .desktop(let item,let saved)=entry.source,!item.running,entry.group == .active,let reason=saved?.queueExplanation {
                    Text(reason).font(.footnote).foregroundStyle(Color.quiet).lineLimit(2)
                }
                HStack(spacing:5) {
                    Image(systemName:device==nil ? "icloud":"desktopcomputer")
                    Text(device.map(studio.shortDeviceName) ?? "Cloud")
                    Spacer(minLength:4)
                    if offline {Text("Offline")}
                    else if let stamp,stamp>0 {Text(Date(timeIntervalSince1970:Double(stamp)/1000),style:.relative).monospacedDigit()}
                }.font(.footnote).foregroundStyle(Color.quiet)
            }
        }.padding(.vertical,max(0,density.spacing-5)).accessibilityElement(children:.combine)
    }
}

struct WorkspaceSearch:View {
    @EnvironmentObject private var s:Studio
    @State private var text=""
    @State private var directory:Data?
    @State private var tools:[ToolListing]=[]
    @State private var error:String?
    @State private var limit=40
    @FocusState private var typing:Bool
    var body:some View {
        List {
            LookupField(label:"Search "+s.projectName,query:$text).focused($typing).listRowSeparator(.hidden)
            if text.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty {
                Section("Recent runs") {
                    ForEach(projectRuns.prefix(6)){row in RunLink(entry:row)}
                }
                Text("Search this project’s runs, requests, files and tools.").foregroundStyle(Color.quiet)
            } else {matches}
        }.listStyle(.plain).navigationTitle("Search").onAppear{typing=true}
            .scrollDismissesKeyboard(.interactively)
            .onChange(of:text){_,_ in limit=40}
            .task(id:s.space?.scope) {
                tools=[];directory=nil;error=nil
                guard let scope=s.space?.scope else{return}
                do {
                    let payload=try await s.client().toolDirectory()
                    let rows=try JSONDecoder().decode([ToolListing].self,from:payload)
                    guard !Task.isCancelled,s.space?.scope==scope else{return}
                    tools=rows;directory=payload
                }catch{if !Task.isCancelled {self.error="Tool search is unavailable. Pull down in Tools to refresh."}}
            }
    }
    private var projectRuns:[RunEntry] {
        let index=s.verifiedReviews
        let cloud=s.liveIndex?.runs.filter{$0.origin == .cloud} ?? []
        return RunEntry.entries(desktops:index?.desktop ?? [],flows:index?.cloud ?? [],jobs:s.jobs,live:(s.liveDesktop ?? [])+cloud)
    }
    @ViewBuilder private var matches:some View {
        let runs=projectRuns.filter { entry in
            if case .desktop(let item,_)=entry.source {return entry.matches(text,device:s.desktopName(item.feed))}
            return entry.matches(text,device:"Cloud")
        }
        let records=s.requests.filter{$0.scope==s.space?.scope && ($0.title+" "+$0.id).containsSearch(text)}
        let files=(s.space?.visible ?? []).filter{$0.path.containsSearch(text)}
        let found=tools.filter{($0.title+" "+ToolListing.name($0.role)+" "+$0.tool).containsSearch(text)}
        if !runs.isEmpty {
            Section("Runs"){ ForEach(runs.prefix(limit)){row in RunLink(entry:row)} }
        }
        if !records.isEmpty { Section("Requests"){ForEach(records.prefix(limit)){row in RequestRow(record:row)}} }
        if let base=s.space,!files.isEmpty {
            Section("Files · \(files.count)") {
                ForEach(files.prefix(limit)){entry in
                    NavigationLink {FileDetail(space:base,entry:entry)} label:{Text(entry.path).lineLimit(3).truncationMode(.middle)}
                }
            }
        }
        if !found.isEmpty {
            Section("Tools") {
                ForEach(Array(found.prefix(limit).enumerated()),id:\.offset){_,row in
                    NavigationLink {WorkerToolLibrary(initial:row.tool,preferredRole:row.role,seed:directory)} label:{
                        Label(row.title+" · "+ToolListing.name(row.role),systemImage:ToolListing.icon(row.role))
                    }
                }
            }
        }
        if let error {Text(error).foregroundStyle(Color.caution)}
        if [runs.count,records.count,files.count,found.count].contains(where:{$0>limit}) {
            Button("Show more results"){limit+=60}
        }
        if runs.isEmpty && records.isEmpty && files.isEmpty && found.isEmpty {
            ContentUnavailableView.search(text:text)
        }
    }
}

struct Connections:View {
    @EnvironmentObject private var s:Studio
    @EnvironmentObject private var account:AccountCloud
    @Environment(\.scenePhase) private var phase
    @State private var checking=false
    @State private var result:String?
    private var healthy:Bool {s.last != nil && s.note==nil && !s.syncing && s.conflictID==nil && s.space != nil && s.snapshot.outbox.isEmpty && !s.notes.contains(where:{$0.conflicts(with:s.space)})}
    var body:some View {
        List {
            NavigationLink {Account()} label:{
                HStack(spacing:16) {
                    Image(systemName:healthy ? "checkmark.icloud":"arrow.triangle.2.circlepath.icloud").font(.largeTitle).foregroundStyle(Color.linkBlue)
                    VStack(alignment:.leading,spacing:5) {
                        Text(healthy ? "Cloud checkpoint synced":s.syncing ? "Syncing with cloud":"Check cloud sync").font(.title2.bold())
                        if let note=s.note {Text(note).foregroundStyle(Color.caution)}
                        if let base=s.space {
                            HStack {Text("Checkpoint \(base.head.revision)");if let last=s.last {Text(last,style:.relative)}}
                                .font(.subheadline).foregroundStyle(Color.quiet)
                        }
                    }
                }.padding(.vertical,8)
            }
            Section {
                let active=s.devices.filter(\.connected)
                let pending=AccountRunner.pending(account.onlineRunners,devices:s.devices,project:s.profile?.projectID ?? "")
                ForEach(active){device in
                    NavigationLink {SyncedSettings(initial:device.feed)} label:{
                        HStack(spacing:16) {
                            Image(systemName:"desktopcomputer").font(.title2)
                            VStack(alignment:.leading,spacing:5) {
                                Text(AccountRunner.displayName(account.onlineRunners,project:s.profile?.projectID ?? "",feed:device.feed,fallback:s.shortDeviceName(device.feed))).font(.headline)
                                Text(device.ready ? "Ready for Mac controls":"Connected · Busy").foregroundStyle(Color.signal)
                            }.font(.subheadline)
                        }.padding(.vertical,7)
                    }.accessibilityIdentifier("connections.feed."+device.feed)
                }
                ForEach(pending) {runner in
                    NavigationLink {advanced} label:{
                        VStack(alignment:.leading,spacing:5) {
                            Label(runner.name,systemImage:"laptopcomputer").font(.headline)
                            let status=runner.status(for:s.profile?.projectID ?? "")
                            Text(status=="No local copy" ? "No local copy of this project" : "Mac online · Waiting for project controls")
                                .font(.subheadline).foregroundStyle(Color.caution)
                        }.padding(.vertical,7)
                    }.accessibilityIdentifier("connections.runner."+runner.id)
                }
                if active.isEmpty {
                    if pending.isEmpty {
                        Label(s.deviceError ? "Can’t reach Mac service" : s.deviceCheck==nil ? "Checking for Macs…" : "No Mac connected",systemImage:"desktopcomputer")
                            .font(.headline)
                    }
                    if !pending.isEmpty || !s.devices.isEmpty || s.deviceError {
                        Text("Checking automatically. Controls return when the Mac reconnects and finishes syncing.")
                            .font(.callout).foregroundStyle(Color.quiet)
                    }
                    if let age=s.devices.map(\.age).min(),let checked=s.deviceCheck {
                        Text("Last project connection \(checked.addingTimeInterval(-Double(age)).formatted(.relative(presentation:.numeric)))")
                            .font(.footnote).foregroundStyle(Color.quiet)
                    }
                }
                NavigationLink("Manage computers & automation"){advanced}
            } header:{heading("Mac connections")} footer:{
                Text("Cloud files can be up to date while Mac controls are unavailable.")
                    .foregroundStyle(Color.quiet)
            }
            if let issue=s.requestError {Text(issue).foregroundStyle(Color.caution)}
            if !s.openRequests.isEmpty {
                Section {
                    ForEach(s.openRequests){row in RequestRow(record:row)}
                    Text("Your Mac may have received the request. Check before sending again.")
                    Button(checking ? "Checking…":"Check receipt"){Task{await refresh()}}
                        .disabled(checking).buttonStyle(EditorButton(primary:true))
                } header:{heading(s.openRequests.count==1 ? "Unconfirmed request":"Unconfirmed requests")}
            }
            if let result {Text(result).foregroundStyle(Color.quiet)}
            NavigationLink("View request history"){RequestHistory()}
            Button("Refresh connections"){Task{await refresh()}}.disabled(checking)
        }.listStyle(.plain).navigationTitle("Connections").navigationBarTitleDisplayMode(.large)
            .refreshable {await refresh()}
            .task(id:phase == .active ? s.foregroundEpoch:nil) {
                guard phase == .active else{return}
                #if DEBUG && targetEnvironment(simulator)
                if SimulatorStudy.enabled && ProcessInfo.processInfo.arguments.contains("--check-reconnect") {
                    SimulatorStudy.openConnections()
                    account.studyReconnect()
                }
                #endif
                await s.monitorDesktops(focused:true)
            }
    }
    private func heading(_ text:String)->some View {Text(text).font(.title2.bold()).foregroundStyle(.primary).textCase(nil)}
    private var advanced:some View {List{DesktopControlSection(reviewsOnly:false)}.navigationTitle("Computers")}
    private func refresh() async {
        guard !checking else{return}
        checking=true;defer{checking=false}
        let pending=s.openRequests.map(\.id)
        await s.pollDesktops()
        if s.deviceError {result="Can’t reach the desktop service. No requests were resent."}
        else if !pending.isEmpty {
            let received=s.requests.filter{pending.contains($0.id) && !$0.uncertain}
            result=received.isEmpty ? "No final receipt yet. Check the Mac before retrying." :
                received.map{$0.title+" · "+($0.ticket?.message ?? "")}.joined(separator:"\n")
        }else { result=nil }
        do {try await account.loadRunners()} catch {result=(result.map{$0+"\n"} ?? "")+"Couldn’t refresh account computers."}
    }
}
private struct RequestRow:View {
    let record:RequestRecord
    @EnvironmentObject private var s:Studio
    var body:some View {
        VStack(alignment:.leading,spacing:5) {
            Text(record.title).font(.headline)
            Text(s.shortDeviceName(record.feed)+" · Request "+record.id.prefix(6).uppercased()).foregroundStyle(Color.quiet)
            if let receipt=record.ticket {Text(receipt.message).font(.callout)}
            Text(record.created,style:.relative).font(.footnote).foregroundStyle(Color.quiet)
        }.padding(.vertical,6).textSelection(.enabled)
    }
}
private struct RequestHistory:View {
    @EnvironmentObject private var s:Studio
    @State private var removing:RequestRecord?
    @State private var issue:String?
    var body:some View {
        List {
            if let issue {Text(issue).foregroundStyle(Color.caution)}
            Section("From this phone") {
                let local=s.requests.filter{$0.scope==s.space?.scope}
                if local.isEmpty {Text("No saved planning requests").foregroundStyle(Color.quiet)}
                ForEach(local){record in
                    RequestRow(record:record).swipeActions {
                        Button("Remove",role:.destructive){removing=record}
                    }
                }
            }
            ForEach(s.devices) {device in
                Section(s.shortDeviceName(device.feed)) {
                    if device.history.isEmpty {Text("No recent receipts").foregroundStyle(Color.quiet)}
                    ForEach(device.history){receipt in
                        VStack(alignment:.leading,spacing:5) {
                            Text(receipt.action).font(.headline);Text(receipt.message)
                            Text(receipt.id).font(.caption.monospaced()).textSelection(.enabled)
                        }
                    }
                }
            }
        }.navigationTitle("Request history").refreshable{await s.pollDesktops()}
            .confirmationDialog("Remove the saved receipt?",isPresented:Binding(get:{removing != nil},set:{if !$0 {removing=nil}}),titleVisibility:.visible,presenting:removing){item in
                Button("Remove from iPhone",role:.destructive){do{try s.clearRequest(item.id)}catch{issue="Couldn’t remove the local receipt."}}
            } message:{item in Text(item.uncertain ? "Check the Mac first. Removing this ticket won’t cancel the request and may allow a duplicate.":"This only removes the local record.")}
    }
}

private struct CloudProgressLabel:View {
    let flow:WorkspaceWorkflow
    let bars:Bool
    var body:some View {
        let tasks=flow.value.execution?.tasks ?? []
        let done=tasks.filter{$0.state=="done"}.count
        RunProgressLabel(title:flow.value.blueprint.title,detail:"Cloud · "+(tasks.isEmpty ? flow.value.stateLabel:"\(done) of \(tasks.count) tasks"),
                         progress:tasks.isEmpty ? nil : Double(done)/Double(tasks.count),symbol:"icloud",bars:bars)
    }
}
