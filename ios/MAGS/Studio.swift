import Foundation
import SwiftUI

// A webhook timestamp or a desktop's file stamp cannot reliably time a
// phone view. Bound each observed change by the previous verified poll's
// start and the board's SwiftUI callback on the same monotonic clock.
struct BoardTiming {
    struct Summary:Equatable {
        let count,p95,p99:Int
    }
    private var samples=[Int]()
    private var baseline:ContinuousClock.Instant?
    private var pending:ContinuousClock.Instant?
    mutating func interrupt() {baseline=nil;pending=nil}
    mutating func received(start:ContinuousClock.Instant,changed:Bool) {
        if changed {pending=pending ?? baseline}
        baseline=start
    }
    mutating func displayed(at time:ContinuousClock.Instant = .now) {
        guard let start=pending else{return}
        pending=nil
        guard time>=start else{return}
        let delta=start.duration(to:time).components
        let milliseconds=Int(delta.seconds)*1000+Int((delta.attoseconds+999_999_999_999_999)/1_000_000_000_000_000)
        if samples.count==256 {samples.removeFirst()}
        samples.append(milliseconds)
    }
    var summary:Summary? {
        guard !samples.isEmpty else{return nil}
        let ordered=samples.sorted()
        func percentile(_ p:Int)->Int {ordered[(ordered.count*p+99)/100-1]}
        return Summary(count:ordered.count,p95:percentile(95),p99:percentile(99))
    }
}

// Shared by pull-to-refresh, foreground monitors and APNs invalidations.
// Hints arriving during a request cause one trailing read. A cancelled flight
// can finish after a new workspace or foreground session has already loaded.
@MainActor private final class ForegroundRead {
    enum Trigger {case manual,monitor,hint,reconnect}
    enum Retry {
        case zero, wait(Duration), network(Duration)
        var delay:Duration {
            switch self {
            case .zero:return .zero
            case .wait(let value),.network(let value):return value
            }
        }
    }
    private var flight:(id:UUID,task:Task<Void,Never>)?
    private var fetching=false
    private var pending=false
    private var started:ContinuousClock.Instant?
    private var backoff:Retry = .zero
    func reset() {
        flight?.task.cancel()
        flight=nil;started=nil;pending=false;fetching=false;backoff = .zero
    }
    func remaining(_ cadence:Duration)->Duration {
        guard let started else{return .zero}
        return max(.zero,max(backoff.delay,cadence)-started.duration(to:.now))
    }
    func run(_ trigger:Trigger,minimum:Duration,load:@escaping @MainActor () async -> Retry) async {
        guard !Task.isCancelled else{return}
        if trigger == .reconnect {
            // A read on the old path can hang until the transport times out.
            // Keep the request spacing and all service-imposed cooldowns.
            if case .network=backoff {backoff = .zero}
            if fetching {
                flight?.task.cancel()
                flight=nil;pending=false;fetching=false
            }
        }
        if let flight {
            if trigger == .hint && fetching {pending=true}
            await flight.task.value
            return
        }
        // Do not trap an explicit refresh behind a monitor waiting out an
        // outage. The monitor will wake again when the cooldown has passed.
        if trigger != .manual,remaining(.zero) > .zero {return}
        let id=UUID()
        let task=Task { @MainActor in
            defer {if flight?.id==id {flight=nil}}
            var urgent=trigger == .manual
            repeat {
                if !urgent {
                    do {try await Task.sleep(for:remaining(minimum))} catch {return}
                }
                guard !Task.isCancelled,flight?.id==id else{return}
                urgent=false;pending=false;fetching=true;started = .now
                let cooldown=await load()
                guard !Task.isCancelled,flight?.id==id else{return}
                fetching=false;backoff=cooldown
                if cooldown.delay > .zero {started = .now;pending=false}
            } while pending
        }
        flight=(id,task)
        await task.value
    }
}

@MainActor final class Studio:ObservableObject {
    @Published var profile:Profile?
    @Published var paired=false
    @Published var workspaceName=""
    var projectTitle:String?
    var projectName:String {projectTitle ?? workspaceName}
    @Published var space:Workspace? {
        didSet {
            if oldValue?.scope != space?.scope {
                activatePreferences()
                suspendDesktops()
                detailBindings=DesktopDetailBindings()
                historyLoad?.cancel(); historyLoad=nil; histories=[:]; delayedHistory=[]; historyDepth=[:]; verifiedWindows=[:]
                indexLoad?.cancel(); indexLoad=nil; reviewIndex=nil; reviewError=nil; indexGeneration=UUID()
            }
        }
    }
    // The home count and the review screen use the same verified workflow
    // records. Unrelated asset changes can reuse this in-memory snapshot.
    @Published private(set) var reviewIndex:ReviewIndex?
    @Published private(set) var reviewError:String?
    private var indexGeneration=UUID()
    private var historyLoad:Task<Void,Never>?
    @Published private(set) var histories=[String:[String:[DesktopActivity.Transition]]]()
    @Published private(set) var delayedHistory=Set<String>()
    @Published private(set) var historyDepth=[String:Int]()
    private var verifiedWindows=[String:[String]]()
    func moreHistory(_ id:String) {
        guard let current=verifiedReviews,let base=space else{return}
        historyDepth[id]=min(8192,(historyDepth[id] ?? 2)+4)
        refreshHistory(current,base,indexGeneration)
    }
    private func refreshHistory(_ index:ReviewIndex,_ base:Workspace,_ stamp:UUID) {
        historyLoad?.cancel()
        guard let journal else { histories=[:]; verifiedWindows=[:]; return }
        let feeds=index.desktop.filter{$0.pageHashes != nil}
        let valid=Set(feeds.map{$0.feed})
        histories=histories.filter{valid.contains($0.key)}
        verifiedWindows=verifiedWindows.filter{valid.contains($0.key)}
        delayedHistory.formIntersection(valid)
        var pending=[DesktopActivity]()
        for feed in feeds {
            let hashes=Array((feed.pageHashes ?? []).suffix(historyDepth[feed.feed] ?? 2))
            if verifiedWindows[feed.feed]==hashes && histories[feed.feed] != nil {continue}
            // Do not display a revoked or redacted page under a newer manifest.
            if let old=verifiedWindows[feed.feed],!hashes.suffix(old.count).elementsEqual(old) {
                histories[feed.feed]=nil
            }
            pending.append(feed)
        }
        historyLoad=Task { [weak self] in
            guard let self else{return}
            await withTaskGroup(of:Void.self) { group in
                for (n,desktop) in pending.enumerated() {
                    if n>=4 {_ = await group.next()}
                    if Task.isCancelled {break}
                    group.addTask { [weak self] in
                        await self?.readHistory(desktop,base,journal,stamp)
                    }
                }
            }
        }
    }
    private func readHistory(_ desktop:DesktopActivity,_ base:Workspace,_ journal:Journal,_ stamp:UUID) async {
        let depth=historyDepth[desktop.feed] ?? 2
        do {
            let api=try await client()
            let rows=try await api.history(desktop,space:base,journal:journal,tail:depth)
            guard !Task.isCancelled,indexGeneration==stamp,space?.scope==base.scope,self.journal?.file==journal.file else{return}
            histories[desktop.feed]=rows
            verifiedWindows[desktop.feed]=Array((desktop.pageHashes ?? []).suffix(depth))
            delayedHistory.remove(desktop.feed)
        } catch {
            guard !Task.isCancelled,indexGeneration==stamp,space?.scope==base.scope else{return}
            delayedHistory.insert(desktop.feed)
        }
    }
    private var indexLoad:Task<ReviewIndex,Error>?
    private var loadingEntries:[Entry]=[]
    private var detailBindings=DesktopDetailBindings()
    func detailContext(_ row:LiveRun)->LiveDetailContext? {
        guard paired,let scope=space?.scope,
              var context=detailBindings.context(row,account:generation,scope:scope) else{return nil}
        context.foreground=foregroundEpoch
        return context
    }
    func detachedCheckpoint(_ row:LiveRun)->Bool {
        guard let feed=row.origin.feed,let current=reviewIndex else{return false}
        return detailBindings.detached(current.entries).contains(feed)
    }
    private func currentReviews(_ index:ReviewIndex)->ReviewIndex {
        let blocked=detailBindings.detached(index.entries)
        guard !blocked.isEmpty else{return index}
        return ReviewIndex(scope:index.scope,entries:index.entries,cloud:index.cloud,
                           desktop:index.desktop.filter{!blocked.contains($0.feed)})
    }
    var earlierDesktopHistory:[DesktopActivity] {
        guard let current=space,let reviewIndex,reviewIndex.matches(current) else{return []}
        let blocked=detailBindings.detached(reviewIndex.entries)
        return reviewIndex.desktop.filter{blocked.contains($0.feed)}
    }
    var verifiedReviews:ReviewIndex? {
        guard let current=space,let reviewIndex,reviewIndex.matches(current) else { return nil }
        return currentReviews(reviewIndex)
    }
    var reviewSummary:ReviewSummary { ReviewSummary(jobs:ready,devices:devices,index:verifiedReviews) }
    var reviewCount:Int { reviewSummary.total }
    // The activity page and device presence can arrive in either order.
    // Derive this join from both current values, including after a process
    // replacement with an unchanged activity token.
    private(set) var liveDesktop:[LiveRun]?
    private func matchLiveDesktops() {
        detailBindings.observe(devices,index:liveIndex,files:reviewIndex?.entries ?? [])
        liveDesktop=liveIndex?.currentDesktopRuns(devices:devices)
    }
    @Published private(set) var liveDelayed=false
    @Published private(set) var liveFailure:String?
    @Published private(set) var liveChecked:Date?
    @Published private(set) var liveIndex:LiveIndex? {didSet{matchLiveDesktops()}}
    private let boardRead=ForegroundRead(),presenceRead=ForegroundRead()
    private var liveToken:String?
    private var boardTiming=BoardTiming()
    var foregroundTiming:BoardTiming.Summary? {boardTiming.summary}
    func boardDisplayed(_ revision:String?) {
        guard revision != nil,revision==liveIndex?.revision,!liveDelayed else{return}
        boardTiming.displayed()
    }
    func interruptBoardTiming() {boardTiming.interrupt()}
    @Published private(set) var foregroundEpoch=UUID()
    @Published private(set) var networkEpoch=UUID()
    private var needsDeviceCheck=false
    private var liveFailures=0
    @Published private(set) var activityHint=UUID()
    var desktopProgress:[DesktopProgress] {
        DesktopProgress.rows(verifiedReviews?.desktop ?? [],live:liveDesktop ?? [])
    }
    var runningDesktops:[DesktopProgress] { desktopProgress.filter(\.running) }
    var cloudRunning:Int { jobs.filter{$0.state=="running"}.count }
    var onlineFeeds:Set<String> {Set(devices.filter(\.connected).map(\.id))}
    private(set) var polledSessions:[String:String]=[:]
    private var onlineSessions:[String:String] {
        Dictionary(devices.compactMap { device -> (String,String)? in
            guard device.connected,let session=device.session,WorkflowSource.isID(session) else{return nil}
            return (device.feed,session)
        },uniquingKeysWith:{first,_ in first})
    }
    var hasMacUpdates:Bool {workflowSources.hasDesktopUpdates}
    func hasUpdate(for item:DesktopProgress)->Bool {
        workflowSources.visibility(item.row) == .current
    }

    var confirmedDesktopCount:Int? {
        guard !liveDelayed,!deviceError,let liveChecked,let deviceCheck,let liveIndex else{return nil}
        // A connected desktop may have reported 74 seconds ago. A phone
        // refresh does not grant that desktop another full presence lease.
        let now=Date(),elapsed=now.timeIntervalSince(deviceCheck)
        guard (0..<75).contains(elapsed),
              devices.allSatisfy({!$0.online || ($0.age>=0 && Double($0.age)+elapsed<75)}),
              let active=liveIndex.active(devices:devices,elapsed:now.timeIntervalSince(liveChecked)) else{return nil}
        // A newer checkpoint may already contain a transition absent from
        // the live snapshot. Avoid an exact zero until the channels converge.
        let known=Set(devices.map(\.feed))
        for source in liveIndex.sources ?? [] where source.running>0 {
            switch source.origin {
            case .unknown:return nil
            case .desktop(let feed):guard known.contains(feed) else{return nil}
            case .cloud:break
            }
        }
        if DesktopProgress.activeCount(runningDesktops,online:onlineFeeds)>active {return nil}
        return active
    }
    var activeDesktopCount:Int { confirmedDesktopCount ?? DesktopProgress.activeCount(runningDesktops,online:onlineFeeds) }
    var runningTotal:Int { activeDesktopCount + cloudRunning }
    var runningBadge:String {
        let value=runningTotal
        if value>99 {return "99+"}
        return String(value)+(confirmedDesktopCount==nil ? "+":"")
    }
    func desktopName(_ id:String)->String {
        guard WorkflowSource.isFeed(id) else{return "Unknown source"}
        return devices.first{$0.id==id}?.name ?? WorkflowSourceInfo.legacyName(nil,feed:id)
    }
    func originName(_ source:String)->String {
        let entry=liveIndex?.sources?.first{$0.source==source}
        switch entry?.origin ?? WorkflowSource(source) {
        case .cloud:return "Cloud"
        case .unknown:return "Unknown source"
        case .desktop(let feed):
            // Never relabel an older session with the replacement's identity.
            if let entry,let device=devices.first(where:{$0.feed==feed}),entry.matches(device) {
                return device.name
            }
            return entry?.name ?? desktopName(feed)
        }
    }
    func networkRestored() async {
        guard !Task.isCancelled,space != nil else{return}
        networkEpoch=UUID()
        boardTiming.interrupt()
        async let board:Void=readWorkflows(.reconnect)
        async let devices:Void=readDesktops(.reconnect)
        _ = await (board,devices)
    }
    func pollWorkflows() async {await readWorkflows(.manual)}
    private func readWorkflows(_ trigger:ForegroundRead.Trigger) async {
        guard let scope=space?.scope else{return}
        let account=generation
        await boardRead.run(trigger,minimum:.milliseconds(1250)) { [weak self] in
            guard let self,self.generation==account,self.space?.scope==scope else{return .zero}
            return await self.fetchWorkflows(scope:scope,account:account)
        }
    }
    private func fetchWorkflows(scope:String,account:UUID) async -> ForegroundRead.Retry {
        let requested=Date(),token=liveToken,start=ContinuousClock.now
        let sessions=onlineSessions
        do {
            var query:[String:Any]=["action":"live","after":0]
            if let token {query["ifBoardToken"]=token}
            let raw=try await client().repository(scope:scope,query:query)
            guard !Task.isCancelled,generation==account,space?.scope==scope else{return .zero}
            let result=try LiveBoardRead.decode(raw,scope:scope,requested:requested,token:token,prior:liveIndex,checked:liveChecked)
            if let revision=result.page.revision {
                boardTiming.received(start:start,changed:liveIndex?.revision != revision)
            } else {boardTiming.interrupt()}
            liveToken=result.token
            polledSessions=result.page.sources==nil ? sessions:[:]
            liveFailures=0
            liveIndex=result.page
            liveChecked=result.checked
            if liveDelayed {liveDelayed=false;liveFailure=nil}
            // The new desktop may have come online moments after a presence
            // read. Keep that check due across unchanged board receipts.
            if !result.unchanged {needsDeviceCheck=result.needsPresence(devices)}
            if needsDeviceCheck,presenceRead.remaining(.seconds(3)) == .zero {
                needsDeviceCheck=false
                if result.needsPresence(devices) {await readDesktops(.monitor)}
            }
            return .zero
        } catch {
            guard !Task.isCancelled,generation==account,space?.scope==scope else{return .zero}
            boardTiming.interrupt()
            liveDelayed=true
            liveFailures=min(4,liveFailures+1)
            let delay:Duration
            switch error {
            case Issue.account,Issue.server(401):
                liveFailure="Sign in to refresh desktop status";delay = .seconds(30)
            case Issue.server(403):
                liveFailure="Desktop access unavailable";delay = .seconds(30)
            case Issue.server(429),Issue.dailyLimit:
                liveFailure=error.localizedDescription;delay = .seconds(60)
            default:
                // Reset an unusable proof so a reconnect can get a full page.
                if !(error is URLError) {liveToken=nil}
                liveFailure="Desktop sync unavailable";delay = .seconds(min(30,2 << liveFailures))
            }
            reportLimit(error)
            return error is URLError ? .network(delay):.wait(delay)
        }
    }
    func workflowCadence(focused:Bool)->Duration {
        if liveDelayed {return .zero} // The shared reader enforces the failure backoff.
        if liveToken==nil {return .seconds(focused && !runningDesktops.isEmpty ? 5 : (runningDesktops.isEmpty ? 20:10))}
        if focused {return .milliseconds(1500)}
        return .seconds(runningDesktops.isEmpty ? 15:4)
    }
    func monitorWorkflows(focused:Bool) async {
        guard let scope=space?.scope else{return}
        let account=generation,epoch=foregroundEpoch
        while !Task.isCancelled && space?.scope==scope && generation==account && foregroundEpoch==epoch {
            await readWorkflows(.monitor)
            guard epoch==foregroundEpoch else{return}
            do {try await Task.sleep(for:boardRead.remaining(workflowCadence(focused:focused)))} catch {return}
        }
    }
    func receivedActivity(scope:String,kind:String) async {
        guard !Task.isCancelled,scope==space?.scope else{return}
        let account=generation,epoch=foregroundEpoch
        activityHint=UUID()
        await readWorkflows(.hint)
        guard !Task.isCancelled,account==generation,foregroundEpoch==epoch,scope==space?.scope else{return}
        if ["macOnline","macOffline","interrupted","toDesktop","returned"].contains(kind) {
            await readDesktops(.hint)
        }
    }
    // A switch away and back to the same scope must also retire an in-flight review.
    private(set) var desktopReviewVisit=UUID()
    func reviewHost(_ selected:DesktopDevice,base:Workspace,visit:UUID)->DesktopDevice? {
        guard !Task.isCancelled,visit==desktopReviewVisit,!deviceError,
              space?.scope==base.scope,space?.head==base.head,selected.ready else{return nil}
        let hosts=devices.filter{$0.feed==selected.feed}
        guard hosts.count==1,let host=hosts.first,host.ready,host.session==selected.session else{return nil}
        return host
    }
    func suspendDesktops() {
        desktopReviewVisit=UUID()
        repairLoads.values.forEach { $0.task.cancel() }
        repairLoads.removeAll()
        repairCache.removeAll()
        repairRequests.removeAll()
        foregroundEpoch=UUID()
        boardTiming=BoardTiming()
        needsDeviceCheck=false
        boardRead.reset()
        presenceRead.reset()
        liveToken=nil
        polledSessions=[:]
        liveFailures=0
        liveIndex=nil
        liveChecked=nil
        liveFailure=nil
        liveDelayed=false
        devices=[]
        deviceCheck=nil
        deviceError=false
    }
    func reviews(in base:Workspace) async throws -> ReviewIndex {
        guard let space,base.scope==space.scope,base.head==space.head else { throw Issue.stale }
        if let prior=reviewIndex,prior.matches(base) { if !delayedHistory.isEmpty { refreshHistory(prior,base,indexGeneration) }; return currentReviews(prior) }
        let entries=ReviewIndex.sources(base)
        if let task=indexLoad,loadingEntries==entries {
            let stamp=indexGeneration
            let result=try await task.value
            guard stamp==indexGeneration,self.space.map(result.matches)==true else{throw Issue.stale}
            return currentReviews(result)
        }
        indexLoad?.cancel()
        let stamp=UUID()
        indexGeneration=stamp;loadingEntries=entries
        let task=Task { () throws -> ReviewIndex in
            if entries.isEmpty { return ReviewIndex(scope:base.scope,entries:[],cloud:[],desktop:[]) }
            let api=try await self.client()
            async let flows=api.workflows(in:base)
            async let feeds=api.desktopActivity(in:base)
            let result=try await (flows,feeds)
            try Task.checkCancellation()
            return ReviewIndex(scope:base.scope,entries:entries,cloud:result.0,desktop:result.1)
        }
        indexLoad=task
        defer { if indexGeneration==stamp { indexLoad=nil } }
        do {
            let result=try await task.value
            guard indexGeneration==stamp,let current=self.space,result.matches(current) else { throw Issue.stale }
            reviewIndex=result;reviewError=nil
            matchLiveDesktops()
            refreshHistory(result,current,stamp)
            return currentReviews(result)
        } catch {
            if indexGeneration==stamp { reviewError="Some run details couldn’t be loaded. Pull down to retry." }
            throw error
        }
    }
    func refreshReviewIndex() async {
        guard let current=space else { return }
        _ = try? await reviews(in:current)
    }
    func refreshMerge(scope:String) async {
        guard !Task.isCancelled,space?.scope==scope else{return}
        let epoch=foregroundEpoch
        async let desktops:Void=pollDesktops()
        async let board:Void=pollWorkflows()
        await sync()
        guard !Task.isCancelled,foregroundEpoch==epoch,space?.scope==scope else{return}
        await refreshReviewIndex()
        _=await (desktops,board)
    }
    func mergeReportFile(scope:String,feed:String)->Entry? {
        guard space?.scope==scope else{return nil}
        return space?.visible.first{$0.path=="Docs/Studio/Reports/"+feed+".json"}
    }
    func mergeEvidence(scope:String,feed:String,idea:String) async throws -> (snapshot:MergeSnapshot,captured:Int64)? {
        guard let base=space,base.scope==scope else{throw Issue.stale}
        guard let file=mergeReportFile(scope:scope,feed:feed) else{return nil}
        let epoch=foregroundEpoch
        guard let length=file.blob?.size,(1...1500000).contains(length) else{throw Issue.invalid}
        let link=try await client()
        let report=try DesktopReport.decode(try await link.contents(file,in:base),feed:feed)
        try Task.checkCancellation()
        guard epoch==foregroundEpoch,mergeReportFile(scope:scope,feed:feed)==file else{throw Issue.stale}
        guard let snapshot=report.reports.project?.mergeChecks?.first(where:{$0.id==idea}) else{return nil}
        return (snapshot,report.captured)
    }
    // Immutable, verified previews can be reused while the same session still offers them.
    private var repairCache:[String:RepairDetail]=[:]
    private var repairLoads:[String:(id:UUID,task:Task<RepairDetail,Error>)]=[:]
    private func repairKey(_ offer:RepairOffer,feed:String,scope:String,session:String)->String {
        [scope,feed,session,offer.id,offer.stage,offer.digest].joined(separator:"/")
    }
    func repairDecision(_ offer:RepairOffer,feed:String,scope:String)->DecisionIdentity {
        var identity=DecisionIdentity(scope:scope,feed:feed,idea:offer.id,kind:"repair-apply",digest:offer.digest,account:settingsKey)
        #if COMPANION_TEST || (DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE)
        if let testRepairDefaults {identity.defaults=testRepairDefaults}
        #endif
        return identity
    }
    func repairDetail(_ offer:RepairOffer,feed:String,scope:String,session:String) async throws->RepairDetail {
        func live()->Bool {
            space?.scope==scope && devices.contains{$0.feed==feed && $0.connected && $0.session==session && $0.repairs?.contains(offer)==true}
        }
        guard live(),offer.valid else {throw Issue.stale}
        let key=repairKey(offer,feed:feed,scope:scope,session:session)
        if let value=repairCache[key]{return value}
        if repairLoads[key]==nil {
            repairLoads[key]=(UUID(),Task {
                let bytes=try await self.client().object(scope,offer.digest)
                try Task.checkCancellation()
                return try offer.verified(bytes)
            })
        }
        guard let load=repairLoads[key] else {throw Issue.stale}
        defer {if repairLoads[key]?.id==load.id {repairLoads[key]=nil}}
        let value=try await load.task.value
        guard live() else{throw Issue.stale}
        if repairCache.count>=12 {repairCache.removeAll()}
        repairCache[key]=value
        return value
    }
    struct RepairRequest {
        let id:UUID, op,session,original,target:String
        let sent=Date()
        var receipt:DesktopDevice.Receipt?
        var error:String?
        var pending:Bool {error==nil}
        var progress:String {
            if receipt==nil {return "Sending request…"}
            if receipt?.state=="queued" {return "Queued · Waiting for desktop…"}
            switch op {
            case "repair-inspect":return "Comparing files…"
            case "repair-plan":return "Agent preparing a draft…"
            case "repair-prepare":return "Preparing a backup…"
            case "repair-choose":return "Preparing a draft of your file choices…"
            case "repair-apply":return "Applying changes and checking the merge…"
            case "repair-recheck":return "Checking completed branches…"
            case "repair-consult":return "Waiting for a second opinion…"
            default:return "Updating review…"
            }
        }
    }
    @Published private(set) var repairRequests:[String:RepairRequest]=[:]
    // A fresh Studio is created for each selection. Don't let an old
    // workspace's delayed reply appear under a newly selected device.
    func conflictMessage(_ conflict:ActionConflict,feed:String,ticket:UUID?=nil)->String? {
        guard !Task.isCancelled,paired,profile?.project==conflict.project,let scope=space?.scope,
              conflict.scope==scope,conflict.desktop==feed,
              ticket==nil || ticket?.uuidString.lowercased()==conflict.rejected else{return nil}
        return conflict.message
    }
    func sendRepair(_ op:String,offer:RepairOffer,owner:DesktopDevice,target:DesktopDevice,base:Workspace,feedback:String=""){
        let key=owner.feed+"/"+offer.id
        let approval=repairDecision(offer,feed:owner.feed,scope:base.scope)
        let account=generation
        let review=RepairConfirmation(offer,on:owner,in:base,index:verifiedReviews)
        guard space?.scope==base.scope,space?.head==base.head,let session=owner.session,
              repairRequests[key]?.pending != true,!approval.pending(on:owner) else{return}
        let id=UUID()
        repairRequests[key]=RepairRequest(id:id,op:op,session:session,original:offer.digest,target:target.feed)
        // Keep monitoring if the user navigates away. Never replay an uncertain command.
        Task {
            @MainActor func active()->Bool {generation==account && space?.scope==base.scope && repairRequests[key]?.id==id}
            do{
                guard active() else{return}
                let api=try await client()
                guard active() else{return}
                let reply=try await api.requestRepair(op,offer:offer,owner:owner,target:target,in:base,ticket:id,feedback:feedback) { [self] in
                    // Token renewal and local quota checks can outlive this review.
                    // Revalidate both endpoints and the displayed revision at dispatch.
                    guard active(),!Task.isCancelled,!deviceError,space?.head==base.head,
                          let host=devices.first(where:{$0.feed==owner.feed}),host.ready,host.session==session,
                          host.repairs?.filter({$0.id==offer.id})==[offer],
                          let dest=devices.first(where:{$0.feed==target.feed}),dest.ready,dest.session==target.session,
                          dest.repairs != nil,!approval.pending(on:host) else{return false}
                    if let index=verifiedReviews, !index.allowsRepair(offer,on:host) {return false}
                    if op=="repair-apply" {
                        let source=repairKey(offer,feed:owner.feed,scope:base.scope,session:session)
                        guard let review,review==RepairConfirmation(offer,on:host,in:base,index:verifiedReviews),
                              repairCache[source]?.stage=="review" else{return false}
                        return approval.reserveRepair(id,offer:offer,on:host)
                    }
                    return true
                }
                guard active() else{return}
                repairRequests[key]?.receipt=reply
                guard ["queued","started"].contains(reply.state) else {
                    approval.rejectedRepair(reply)
                    repairRequests[key]?.error=reply.message
                    return
                }
                for pass in 0..<110 {
                    guard active() else{return}
                    await pollDesktops()
                    guard active() else{return}
                    if !deviceError {
                        guard let host=devices.first(where:{$0.feed==owner.feed}),host.session==session,host.connected,
                              let dest=devices.first(where:{$0.feed==target.feed}),dest.connected,dest.session==target.session
                        else {throw Issue.stale}
                        let ack=dest.confirmed(repairRequests[key]?.receipt ?? reply)
                        if !["queued","started"].contains(ack.state) {
                            approval.rejectedRepair(ack)
                            repairRequests[key]?.error=ack.message
                            return
                        }
                        if repairRequests[key]?.receipt?.state != ack.state {repairRequests[key]?.receipt=ack}
                        let next=host.repairs?.first{$0.id==offer.id && $0.stage != "advice"}
                        let consulted=dest.repairs?.contains{$0.id==offer.id && $0.stage=="advice" && target.repairs?.contains($0) != true}==true
                        let completed=next.map{$0.digest != offer.digest && !$0.busy} ?? false
                        if ack.state=="started" && ((op=="repair-consult" ? consulted:completed) || (next==nil && ["repair-apply","repair-recheck"].contains(op))) {
                            repairRequests[key]=nil
                            if op=="repair-apply" || op=="repair-recheck" {await sync();await refreshReviewIndex()}
                            return
                        }
                    }
                    try await Task.sleep(for:.milliseconds(pass<6 ? 850:pass<15 ? 1700:3500))
                }
                if active(){repairRequests[key]?.error="Still waiting for a result. Check Recent requests on the owning Mac."}
            }catch Issue.stale{
                if active(){repairRequests[key]?.error="This review or its desktop changed. Refresh before continuing."}
            }catch{
                guard active() else{return}
                switch error {
                case let conflict as ActionConflict:
                    repairRequests[key]?.error=conflictMessage(conflict,feed:target.feed,ticket:id)
                        ?? "The desktop changed. Refresh the comparison."
                case Issue.server(let code) where op=="repair-choose" && [400,404,422].contains(code):
                    repairRequests[key]?.error="File choices aren’t available on this connection. Refresh or open the owning desktop. No draft was confirmed."
                case Issue.stale,Issue.conflict:
                    repairRequests[key]?.error="The desktop, comparison or branch changed. Refresh to review the latest version."
                default:
                    repairRequests[key]?.error="Couldn’t confirm the result. Check Recent requests before sending another request."
                }
            }
        }
    }
    @Published var devices:[DesktopDevice]=[] {didSet{matchLiveDesktops()}}
    @Published var deviceCheck:Date?
    @Published var deviceError=false
    @Published private(set) var limitMessage:String?
    private func reportLimit(_ error:Error) {
        if case Issue.dailyLimit=error { limitMessage=error.localizedDescription }
        if case Issue.server(429)=error { limitMessage=error.localizedDescription }
    }
    func pollDesktops() async {await readDesktops(.manual)}
    private func readDesktops(_ trigger:ForegroundRead.Trigger) async {
        guard let base=space else{return}
        let account=generation
        await presenceRead.run(trigger,minimum:.seconds(2)) { [weak self] in
            guard let self,self.generation==account,self.space?.scope==base.scope else{return .zero}
            let requested=Date()
            do {
                let rows=try await self.client().desktops(in:base)
                guard !Task.isCancelled,self.generation==account,self.space?.scope==base.scope else{return .zero}
                let previous=self.onlineSessions
                self.devices=rows
                self.reconcileRequests(rows)
                self.deviceCheck=requested
                self.deviceError=false
                if self.paired,!self.onlineSessions.isEmpty,previous != self.onlineSessions {
                    let epoch=self.foregroundEpoch
                    // The board can already be awaiting this presence read.
                    Task { [weak self] in
                        guard let self,self.generation==account,self.foregroundEpoch==epoch,
                              self.space?.scope==base.scope else{return}
                        await self.readWorkflows(.hint)
                    }
                }
                return .zero
            } catch {
                guard !Task.isCancelled,self.generation==account,self.space?.scope==base.scope else{return .zero}
                self.devices=[]
                self.deviceCheck=nil
                self.deviceError=true
                self.reportLimit(error)
                switch error {
                case Issue.server(429),Issue.dailyLimit:return .wait(.seconds(60))
                case is URLError:return .network(.seconds(30))
                default:return .wait(.seconds(30))
                }
            }
        }
    }
    func monitorDesktops(focused:Bool=false) async {
        let epoch=foregroundEpoch
        while !Task.isCancelled && space != nil && foregroundEpoch==epoch {
            await readDesktops(.monitor)
            guard foregroundEpoch==epoch else{return}
            let pending=devices.contains{$0.last?.state=="queued" || $0.tool != nil || $0.repairs?.contains(where: \.busy)==true}
            let reconnecting=focused && !devices.contains(where: \.connected)
            let delay=deviceError ? 30 : (pending || reconnecting ? 3 : focused ? 12 : 18)
            do {try await Task.sleep(for:.seconds(delay))}
            catch {return}
        }
    }
    @Published var snapshot=Snapshot()
    @Published var busy=false
    @Published var syncing=false
    @Published var note:String?
    @Published var last:Date?
    @Published private(set) var conflictID:String?
    var conflict:Bool { conflictID != nil }
    @Published private(set) var notes:[WorkspaceNote]=[]
    @Published private(set) var sendingNote:UUID?
    @Published private(set) var noteStorageError:String?
    @Published private(set) var noteReceipt:String?
    private var noteStore:NoteStore?

    private func openNotes(_ journal:Journal) {
        notes=[]
        noteReceipt=nil
        noteStore=nil
        noteStorageError=nil
        do {
            let store=try NoteStore(journal:journal,name:workspaceName)
            notes=try store.load()
            noteStore=store
        } catch {
            noteStorageError="Couldn’t read the drafts on this device. Reopen the app to retry."
        }
    }
    private func persist(_ next:[WorkspaceNote]) throws {
        guard let store=noteStore,try Workspace.scope(for:workspaceName)==store.scope else { throw Issue.account }
        try store.save(next)
        notes=next
    }
    func keep(_ item:WorkspaceNote,replacing previous:WorkspaceNote?) throws {
        let existing=notes.first { $0.path==item.path }
        guard existing==previous else { throw Issue.stale }
        if let previous,previous.id==sendingNote { throw Issue.busy }
        var next=notes.filter{$0.path != item.path}
        next.append(item)
        try persist(next)
        noteReceipt=nil
    }
    func discard(_ item:WorkspaceNote) throws {
        guard sendingNote != item.id else { throw Issue.busy }
        guard notes.contains(item) else { throw Issue.stale }
        try persist(notes.filter{$0.id != item.id})
    }
    private func sendNotes(_ api:Transport) async throws {
        // Work from a fixed list. During a suspension the user may remove a
        // later draft or replace it with a new version, which gets a new ID.
        for item in notes where item.queued {
            try Task.checkCancellation()
            guard !busy,let base=space,base.scope==noteStore?.scope else { return }
            guard notes.contains(item),let entry=base.visible.first(where:{$0.path==item.path}),
                  let blob=entry.blob else { continue }
            let body=Data(item.text.utf8)
            guard blob.h==body.digest || blob.h==item.original else { continue }
            sendingNote=item.id
            busy=true
            defer { sendingNote=nil;busy=false }
            if blob.h==body.digest {
                // The last publish may have committed before the app quit.
                // Verify the stored bytes before retiring the local copy.
                guard try await api.contents(entry,in:base)==body else { throw Issue.invalid }
            } else {
                let updated=try await api.saveNote(item.text,entry:entry,in:base)
                try accept(updated)
            }
            try Task.checkCancellation()
            try persist(notes.filter{$0.id != item.id})
            noteReceipt="\(item.path) synced in checkpoint \(space?.head.revision ?? base.head.revision)."
        }
    }

    private var accountToken:(() async throws -> String)?
    @Published private(set) var requests:[RequestRecord]=[]
    @Published private(set) var requestError:String?
    private var journal:Journal? {
        didSet {
            requests=[];requestError=nil
            if let journal {
                do {requests=try DeliveryLedger(journal).read()}
                catch {requestError="Couldn’t read saved request receipts. Unlock this iPhone and try again."}
            }
        }
    }
    func remember(_ request:AgentRequest,on mac:DesktopDevice) throws {
        guard let journal,request.workspace.scope==space?.scope else {throw Issue.stale}
        let ledger=DeliveryLedger(journal)
        var list=try ledger.read()
        let next=RequestRecord(request,mac:mac)
        if let prior=list.first(where:{$0.id==next.id}) {
            guard prior.scope==next.scope,prior.feed==next.feed,prior.fingerprint==next.fingerprint,prior.state==nil else{throw Issue.conflict}
            return
        }
        if list.contains(where:{$0.uncertain && $0.scope==next.scope && $0.feed==next.feed && $0.fingerprint==next.fingerprint}) {
            throw Issue.conflict
        }
        list.insert(next,at:0)
        list=list.enumerated().compactMap { $0.offset < 60 || $0.element.uncertain ? $0.element:nil }
        try ledger.save(list)
        requests=list;requestError=nil
    }
    func reconcileRequests(_ devices:[DesktopDevice],explicit:(String,DesktopDevice.Receipt)?=nil) {
        guard let journal else{return}
        var next=requests
        for i in next.indices where next[i].uncertain && next[i].scope==space?.scope {
            if let explicit,explicit.0==next[i].feed {next[i].reconcile([explicit.1])}
            let feed=next[i].feed
            if let device=devices.first(where:{$0.feed==feed && $0.validHistory}) {next[i].reconcile(device.history)}
        }
        guard next != requests else{return}
        do {try DeliveryLedger(journal).save(next);requests=next;requestError=nil}
        catch {requestError="Couldn’t save receipts. Check the Mac before trying again."}
    }
    func clearRequest(_ id:String) throws {
        guard let journal else {throw Issue.stale}
        let next=requests.filter{$0.id != id || $0.scope != space?.scope}
        try DeliveryLedger(journal).save(next)
        requests=next
    }

    func controlStore(owner:String,feed:String,idea:String,task:String?)->DesktopControlStore? {
        guard paired,let journal,let scope=space?.scope,let project=profile?.project,
              credentials?.subject==owner else{return nil}
        return DesktopControlStore(journal:journal,owner:owner,project:project,scope:scope,feed:feed,idea:idea,task:task)
    }
    private var phoneWorkflowFlights=Set<String>()
    private func phoneWorkflowStore(feed:String)->PhoneWorkflowStore? {
        guard paired,let journal,let owner=credentials?.subject,
              let profile,profile.api==Profile.awsAccount.api,let project=profile.project,
              let scope=space?.scope else{return nil}
        return PhoneWorkflowStore(journal:journal,owner:owner,project:project,scope:scope,
            feed:feed,phone:CompanionIdentity.installation)
    }
    func savedPhoneWorkflow(feed:String) throws ->PhoneWorkflowStart? {
        try phoneWorkflowStore(feed:feed)?.read()
    }
    func checkPhoneWorkflow(feed:String,intent:String) async throws ->PhoneWorkflowBrief.Status {
        guard let store=phoneWorkflowStore(feed:feed),let start=try store.read(),start.brief.intent==intent
            else{throw Issue.stale}
        let clock=generation
        let api=try await client()
        guard generation==clock,space?.scope==store.scope else{throw Issue.stale}
        let status=try await api.phoneWorkflowStatus(start.brief)
        guard generation==clock,space?.scope==store.scope,let current=try store.read(),current.brief==start.brief
            else{throw Issue.stale}
        if let previous=current.observed,status.state.progress<previous.state.progress {throw Issue.stale}
        if let prepared=current.prepared,let observed=status.prepared,prepared != observed {throw Issue.stale}
        if let confirmed=current.confirmed,let observed=status.confirmed,confirmed != observed {throw Issue.stale}
        // A monitoring read can reconcile a lost response, but never sends or
        // confirms another brief. Avoid changing the journal during a send.
        if !phoneWorkflowFlights.contains(feed) {
            var next=current
            if next.prepared==nil {next.prepared=status.prepared}
            if next.confirmed==nil {next.confirmed=status.confirmed}
            if status.state != .unverified {next.observed=status}
            if next != current {try store.replace(current,with:next)}
        }
        return status
    }
    func sendDesktopBrief(_ prompt:String,id:UUID,device:DesktopDevice,in base:Workspace,
                          replacingIntent:String?=nil) async throws ->DesktopDevice.Receipt {
        guard let profile,space?.scope==base.scope,space?.head==base.head,device.ready,let session=device.session
            else{throw Issue.stale}
        let clock=generation
        let feed=device.feed
        guard phoneWorkflowFlights.insert(feed).inserted else{throw Issue.busy}
        defer {phoneWorkflowFlights.remove(feed)}
        let text=prompt.trimmingCharacters(in:.whitespacesAndNewlines)
        let store=phoneWorkflowStore(feed:feed)
        let previous=try store?.read()
        func live(_ requiresPhone:Bool) throws {
            guard generation==clock,self.profile==profile,space?.scope==base.scope,space?.head==base.head,
                  devices.contains(where:{$0.feed==feed && $0.session==session && $0.ready &&
                      (!requiresPhone || $0.supportsPhoneIntake)}) else{throw Issue.stale}
        }
        if let previous,previous.brief.prompt==text,let receipt=previous.receipt,
           replacingIntent != previous.brief.intent {
            return receipt
        }
        if !device.supportsPhoneIntake && (previous==nil || previous?.confirmed != nil) {
            let api=try await client()
            try live(false)
            return try await api.runOnDesktop(device,in:base,id:id,prompt:text)
        }
        guard let store else{throw Issue.account}
        let route=DesktopControlIntent.Route(owner:store.owner,project:store.project,phone:store.phone,
            scope:base.scope,feed:feed,session:session)
        var start:PhoneWorkflowStart
        if let previous,previous.confirmed==nil,previous.brief.route==route,
           previous.brief.prompt==text,replacingIntent != previous.brief.intent {
            start=previous
        } else {
            if let previous,previous.prepared != nil {
                let replacing=replacingIntent==previous.brief.intent
                if previous.confirmed==nil || replacing {
                    guard replacing else{throw Issue.busy}
                    let status=try await checkPhoneWorkflow(feed:feed,intent:previous.brief.intent)
                    guard status.state.canStartAnother else{throw Issue.busy}
                    try live(true)
                }
            }
            let brief=try PhoneWorkflowBrief(route:route,id:id,prompt:text)
            start=PhoneWorkflowStart(brief:brief)
            try store.replace(previous,with:start)
        }
        let api=try await client()
        try live(true)
        if start.prepared==nil {
            let evidence=try await api.preparePhoneWorkflow(start.brief)
            try live(true)
            var next=start
            next.prepared=evidence
            try store.replace(start,with:next)
            start=next
        }
        guard let prepared=start.prepared else{throw Issue.invalid}
        try Task.checkCancellation()
        let evidence=try await api.confirmPhoneWorkflow(start.brief,prepared:prepared)
        // The response may arrive after a navigation or account switch. It
        // only updates the original account's protected journal, by equality.
        var complete=start
        complete.confirmed=evidence
        try store.replace(start,with:complete)
        guard let receipt=complete.receipt else{throw Issue.invalid}
        return receipt
    }
    func deviceInbox(_ scope:String)->DeviceInbox? {
        journal.map{DeviceInbox($0,scope,device:CompanionIdentity.installation)}
    }
    var projectJournalURL:URL? {journal?.file}
    var savedResults:SavedResults? { journal.map { SavedResults(journal:$0) } }
    @Published var savedVersion=0
    func clearSaved() {
        do {
            try savedResults?.clear()
            savedVersion &+= 1
        } catch { note=error.localizedDescription }
    }
    private var credentials:Credential?
    private var timer:Task<Void,Never>?
    private var generation=UUID()
    private var intents=CompanionIntents()


    #if COMPANION_TEST || (DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE)
    var testTransport:Transport?
    var testRepairDefaults:UserDefaults?
    #endif
    #if DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE
    init(mergeSimulator:Transport,defaults:UserDefaults) {
        testTransport=mergeSimulator
        testRepairDefaults=defaults
    }
    #endif
    #if COMPANION_TEST
    init(journal:Journal,workspaceName:String) throws {
        self.journal=journal
        snapshot=try journal.load()
        self.workspaceName=workspaceName
        openNotes(journal)
    }
    #endif
    // Build 68 never starts networking from a saved, user-imported service profile.
    // Leave the offline journal and Keychain entries intact for recovery.
    init() {}
    var serviceJobs:[Job] { snapshot.recent.compactMap { snapshot.jobs[$0] } }
    var jobs:[Job] { serviceJobs.filter { $0.belongs(to:space?.scope) } }
    var unidentifiedJobs:[Job] { serviceJobs.filter { $0.plan==["project.run"] && $0.target==nil } }
    @Published private(set) var identifyingJobs=false
    @Published private(set) var identificationError=false
    var jobWorkspaceNames:[String:String] {
        var names=[String:String]()
        for name in recentWorkspaces+[workspaceName] {
            if let scope=try? Workspace.scope(for:name) { names[scope]=name }
        }
        return names
    }
    func jobWorkspace(_ job:Job) -> String {
        guard job.plan==["project.run"] else { return "Service preview" }
        guard let scope=job.projectScope else { return "Workspace unverified" }
        return jobWorkspaceNames[scope] ?? "Workspace "+String(scope.prefix(8))
    }
    // A bounded migration for pre-index jobs. Only keep verified labels. Never
    // cache prompts, file contents or credentials in the journal's job list.
    func identifyJobs(_ older:[Job]) async {
        guard !identifyingJobs,paired,let file=journal?.file,!older.isEmpty else {return}
        identifyingJobs=true
        identificationError=false
        defer {identifyingJobs=false}
        do {
            let api=try await client()
            var labels=[String:JobTarget]()
            for job in older.prefix(20) {
                guard !Task.isCancelled,journal?.file==file,paired else {return}
                guard job.plan==["project.run"],snapshot.jobs[job.id]?.target==nil else {continue}
                do {
                    let raw=try await api.object(job.commit,job.input)
                    labels[job.id]=try JobTarget.verified(raw,for:job)
                } catch { if Task.isCancelled {return};identificationError=true }
            }
            guard !Task.isCancelled,paired,journal?.file==file,!labels.isEmpty else {return}
            var next=snapshot
            for job in older.prefix(20) {
                guard let label=labels[job.id],var current=next.jobs[job.id],current.input==job.input,current.commit==job.commit,current.target==nil else {continue}
                current.target=label
                if current.valid {next.jobs[job.id]=current}
            }
            try save(next)
        } catch { if !Task.isCancelled { identificationError=true } }
    }
    var ready:[Job] { jobs.filter { $0.state=="review" || ($0.recovery?.pending==true && $0.recovery?.scope==space?.scope) } }
    // Each selection gets a fresh Studio. A late completion from another project
    // can only update the old instance and its own protected journal.
    func open(_ p:Profile, name:String, grant:Credential, workspace:Workspace,
              token:@escaping () async throws -> String) throws {
        guard !paired, p == (try Profile.accountProject(p.projectID)),
              workspace.scope == (try Workspace.scope(for:name)) else {throw Issue.account}
        profile=p
        workspaceName=name
        accountToken=token
        try activate(p,grant)
        space=workspace
        connectionCheck="Workspace verified at checkpoint \(workspace.head.revision)."
    }
    func disconnect() {
        monitor(false)
        generation=UUID()
        intents=CompanionIntents()
        accountToken=nil
        paired=false
        settingsWriter?.cancel()
        historyLoad?.cancel();historyLoad=nil;histories=[:];delayedHistory=[];historyDepth=[:];verifiedWindows=[:]
        indexLoad?.cancel();indexLoad=nil;reviewIndex=nil;reviewError=nil;indexGeneration=UUID()
        suspendDesktops()
        detailBindings=DesktopDetailBindings()
    }
    private func activate(_ p:Profile,_ grant:Credential) throws {
        var dir=try FileManager.default.url(for:.applicationSupportDirectory,in:.userDomainMask,appropriateFor:nil,create:true)
            .appendingPathComponent("MAGS",isDirectory:true)
        try FileManager.default.createDirectory(at:dir,withIntermediateDirectories:true)
        var options=URLResourceValues()
        options.isExcludedFromBackup=true
        try dir.setResourceValues(options)
        let key=Data((p.namespace+"|"+grant.subject).utf8).digest
        let store=Journal(file:dir.appendingPathComponent(key+".json"))
        snapshot=try store.load()
        journal=store
        openNotes(store)
        credentials=grant
        paired=true
    }
    @Published private(set) var connectionCheck:String?
    @Published private(set) var phoneResult:String?
    func phoneCheck(_ code:String) async {
        guard paired,!busy,!syncing else { return }
        busy=true
        phoneResult="Exchanging two test messages…"
        defer { busy=false }
        do {
            let api=try await client()
            try await api.phoneCheck(code:code)
            phoneResult="Both replies saved. Look for confirmation on your computer."
        } catch { phoneResult="Phone test incomplete. Check the code and start a fresh test on desktop." }
    }
    func verify() async {
        guard paired,!busy,!syncing else { return }
        busy=true
        defer { busy=false }
        do {
            let api=try await client()
            let verified=try await api.checkConnection(workspaceName,previous:space)
            try accept(verified)
            connectionCheck="Account, events and workspace verified at checkpoint \(verified.head.revision)."
        } catch { connectionCheck=error.localizedDescription }
    }
    // The journal belongs to the signed-in account and service project.
    private var recentKey:String? { journal.map { "MAGS.recentWorkspaces."+$0.file.lastPathComponent } }
    var recentWorkspaces:[String] {
        guard let recentKey else { return [] }
        return (UserDefaults.standard.stringArray(forKey:recentKey) ?? []).filter { $0 != workspaceName }
    }

    #if COMPANION_TEST
    func switchWorkspace(to name:String,create:Bool=false) async throws {
        guard paired,let profile,let journal,let recentKey else { throw Issue.account }
        guard !busy,!syncing else { throw Issue.busy }
        _ = try Workspace.scope(for:name)
        guard name != workspaceName else { return }
        busy=true
        defer { busy=false }

        let api=try await client()
        let destination=try await api.checkConnection(name,create:create)
        let history=[name,workspaceName]+recentWorkspaces.filter { $0 != name }
        UserDefaults.standard.set(Array(history.prefix(12)),forKey:recentKey)
        UserDefaults.standard.set(name,forKey:profile.namespace)
        workspaceName=name
        space=destination
        openNotes(journal)
        last=nil
        note=nil
        connectionCheck="Workspace verified at checkpoint \(destination.head.revision)."
    }

    #endif
    func taskExecution(scope:String,feed:String,idea:String,task:String) async throws -> [String:Any] {
        let account=generation,epoch=foregroundEpoch
        guard paired,space?.scope==scope else {throw Issue.stale}
        let api=try await client()
        guard generation==account,foregroundEpoch==epoch,space?.scope==scope else {throw Issue.stale}
        let row=try await api.repository(scope:scope,
            query:["action":"task-execution","feed":feed,"idea":idea,"task":task])
        guard generation==account,foregroundEpoch==epoch,space?.scope==scope else {throw Issue.stale}
        return row
    }

    func client() async throws -> Transport {
        #if DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE
        guard let testTransport else{throw Issue.account}
        return testTransport
        #else
        #if DEBUG && targetEnvironment(simulator)
        if SimulatorStudy.enabled {return SimulatorStudy.transport()}
        #endif
        #if COMPANION_TEST
        if let testTransport { return testTransport }
        #endif
        let id=generation
        guard paired,let p=profile,let accountToken else {throw Issue.account}
        let token=try await accountToken()
        guard paired,id==generation else { throw Issue.account }
        return Transport(profile:p,token:token,intents:intents)
        #endif
    }
    @Published private(set) var preferences=PreferenceCache()
    @Published private(set) var settingsDelayed=false
    private var settingsWriter:Task<Void,Never>?
    private var settingsGeneration=UUID()
    private var settingsKey:String? {
        guard let scope=space?.scope,let profile,let credentials else{return nil}
        return "MAGS.preferences."+Data((profile.namespace+"|"+credentials.subject+"|"+scope).utf8).digest
    }
    private func activatePreferences(){
        settingsGeneration=UUID()
        settingsWriter?.cancel();settingsWriter=nil;settingsDelayed=false
        preferences=settingsKey.flatMap{UserDefaults.standard.data(forKey:$0)}.flatMap{try? JSONDecoder().decode(PreferenceCache.self,from:$0)} ?? PreferenceCache()
        preferences.discardRetiredLimits()
    }
    private func persistPreferences(){
        if let key=settingsKey,let data=try? JSONEncoder().encode(preferences){
            UserDefaults.standard.set(data,forKey:key)
        }
    }
    func reloadSettings(_ feed:String) async {
        guard let scope=space?.scope,let key=settingsKey else{return}
        do {
            let page=try await client().preferences(scope:scope,feed:feed)
            guard key==settingsKey,!Task.isCancelled else{return}
            if preferences.pages[feed] != page {preferences.receive(page,feed:feed);persistPreferences()}
            settingsDelayed=false
            sendPreferences()
        }catch{if key==settingsKey && !Task.isCancelled {settingsDelayed=true}}
    }
    func changeSetting(_ feed:String,_ name:String,_ value:Int,version:Int){
        guard settingsKey != nil,PreferencePage.accepts(name,value,feed:feed) else{return}
        let edit=PreferenceEdit(feed:feed,name:name,value:value,version:version,stamp:UUID())
        guard preferences.pages[feed]?.fields[name]?.version==version else{
            preferences.conflicts.insert(edit.id);persistPreferences();return
        }
        preferences.conflicts.remove(edit.id)
        preferences.outbox[edit.id]=edit
        persistPreferences()
        sendPreferences()
    }
    private func sendPreferences(){
        guard settingsWriter==nil,!preferences.outbox.isEmpty,let scope=space?.scope,let key=settingsKey else{return}
        let generation=settingsGeneration
        settingsWriter=Task { [weak self] in
            guard let self else{return}
            defer{if self.settingsGeneration==generation{self.settingsWriter=nil}}
            try? await Task.sleep(for:.milliseconds(320))
            var deferred=Set<UUID>()
            while !Task.isCancelled,self.settingsKey==key,self.settingsGeneration==generation,
                  let edit=self.preferences.outbox.values.first(where:{!deferred.contains($0.stamp)}) {
                do {
                    let api=try await self.client()
                    guard self.settingsKey==key,!Task.isCancelled,self.preferences.outbox[edit.id]==edit else{continue}
                    let page=try await api.preferences(scope:scope,feed:edit.feed,edit:edit)
                    guard self.settingsKey==key,self.settingsGeneration==generation else{return}
                    self.preferences.receive(page,feed:edit.feed)
                    if self.preferences.outbox[edit.id]==edit { self.preferences.outbox.removeValue(forKey:edit.id) }
                    self.persistPreferences()
                } catch Issue.conflict {
                    guard self.settingsKey==key,self.settingsGeneration==generation else{return}
                    if self.preferences.outbox[edit.id]==edit {
                        self.preferences.outbox.removeValue(forKey:edit.id)
                        self.preferences.conflicts.insert(edit.id)
                        self.persistPreferences()
                    }
                    await self.reloadSettings(edit.feed)
                } catch {
                    guard self.settingsKey==key,self.settingsGeneration==generation,!Task.isCancelled else{return}
                    self.settingsDelayed=true
                    deferred.insert(edit.stamp)
                }
            }
        }
    }
    func monitor(_ on:Bool){
        let previous=timer
        previous?.cancel()
        guard on,paired else { return }
        timer=Task { [weak self] in
            // A cancelled request can still be unwinding when the scene
            // becomes active again. Let it release syncing before the first
            // foreground poll, or sync() will skip that poll entirely.
            await previous?.value
            var delay=4
            while !Task.isCancelled {
                guard let self else { return }
                self.sendPreferences()
                await self.sync()
                let pending = !self.snapshot.outbox.isEmpty && !self.conflict
                delay=self.note==nil || self.conflict ? (pending ? 4 : 15) : min(60,delay*2)
                try? await Task.sleep(for:.seconds(delay))
            }
        }
    }
    private func save(_ next:Snapshot) throws {
        guard let journal else { throw Issue.account }
        try journal.save(next)
        snapshot=next
    }
    func queue(_ draft:Draft) async {
        do {
            guard profile?.permits(draft)==true else { throw Issue.disabledPreview }
            try save(snapshot.enqueue(draft))
            await sync()
        } catch { note=error.localizedDescription }
    }
    func submitTask(_ item:Draft) async throws {
        guard paired,profile?.permits(item)==true,item.command.plan==["project.run"] else { throw Issue.invalid }
        try save(snapshot.enqueue(item))
        await sync()
    }
    func discardRequest(_ item:Draft) async {
        guard !syncing,let profile,snapshot.outbox.contains(where:{$0.id==item.id}),
              conflictID==item.id || snapshot.decisionIsParked(item.id) || !profile.permits(item) else { return }
        var next=snapshot
        next.removeRequest(item.id)
        do {
            try save(next)
            if conflictID==item.id { conflictID=nil }
            await sync()
        } catch { note=error.localizedDescription }
    }
    private func pull(_ api:Transport) async throws {
        while true {
            let page=try await api.events(after:snapshot.cursor)
            try Task.checkCancellation()
            if !page.isEmpty { try save(snapshot.applying(page)) }
            if page.count<100 { return }
        }
    }
    func write(in base:Workspace,action:(Transport) async throws -> Workspace) async throws -> Workspace {
        guard !busy else { throw Issue.busy }
        guard paired,space?.scope==base.scope else { throw Issue.account }
        busy=true
        defer { busy=false }
        let api=try await client()
        let updated=try await action(api)
        guard updated.scope==base.scope else { throw Issue.invalid }
        try accept(updated)
        return updated
    }
    private func accept(_ latest:Workspace) throws {
        if let old=space {
            guard old.scope==latest.scope else { throw Issue.invalid }
            // A foreground refresh can finish after a newer local write.
            if latest.head.revision<old.head.revision { return }
            if latest.head==old.head { return }
            guard latest.head.revision>old.head.revision else { throw Issue.invalid }
        }
        space=latest
    }
    func exchange(_ api:Transport) async throws {
        try await pull(api)
        var delivered=false
        var deliveryError:Error?
        // Older builds could queue a generator the paired service cannot run.
        // Preserve these entries without blocking decisions for other jobs.
        while !conflict,let first=snapshot.outbox.first(where:{
            !snapshot.decisionIsParked($0.id) && api.profile.permits($0)
        }) {
            try Task.checkCancellation()
            do {
                try await api.deliver(first)
            } catch Issue.staleDecision {
                try Task.checkCancellation()
                var next=snapshot
                next.parkDecision(first.id)
                try save(next)
                continue
            } catch Issue.conflict {
                conflictID=first.id
                break
            } catch {
                try Task.checkCancellation()
                if case Issue.account=error {
                    if first.command.plan==["project.run"] { conflictID=first.id;break }
                    throw error
                }
                deliveryError=error
                break
            }
            try Task.checkCancellation()
            var next=snapshot
            next.removeRequest(first.id)
            try save(next)
            delivered=true
        }
        if delivered { try await pull(api) }
        // A pending decision cannot block read-only refreshes of the project files.
        let latest=try await api.workspace(named:workspaceName,previous:space)
        try Task.checkCancellation()
        try accept(latest)
        if let deliveryError { throw deliveryError }
        try await sendNotes(api)
        if conflict { throw Issue.conflict }
    }
    func sync() async {
        guard paired,!syncing,!busy else { return }
        syncing=true
        defer { syncing=false }
        do {
            let api=try await client()
            try await exchange(api)
            limitMessage=nil
            last=Date()
            note=nil
        } catch is CancellationError { }
          catch Issue.conflict {
            note=conflict ? "A queued request could not be delivered. Open Sync to review the queue. Files still refresh." : "The workspace changed while saving. Your note is safe in Files."
        }
          catch { if !Task.isCancelled { reportLimit(error);note=error.localizedDescription } }
    }
}

#if DEBUG && targetEnvironment(simulator)
extension Studio {
    static func studyWorkspace()->Studio {
        let result=Studio()
        let mac=SimulatorStudy.mac,session=SimulatorStudy.session
        if SimulatorStudy.checkRunActions {
            result.credentials=Credential(subject:SimulatorStudy.owner,access:"offline-ui-check",expires:.distantFuture)
            result.journal=Journal(file:FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString+".json"))
        }
        result.workspaceName="Heartjack";result.profile=SimulatorStudy.profile
        result.paired=true
        result.space=SimulatorStudy.space
        let list=[SimulatorStudy.run(),SimulatorStudy.run(plan:true),SimulatorStudy.readyToMerge()]
        let activity=DesktopActivity(v:1,feed:mac,items:list)
        result.reviewIndex=ReviewIndex(scope:SimulatorStudy.space.scope,entries:[],cloud:[],desktop:[activity])
        result.devices=[DesktopDevice(messageVersion:1,pauseVersion:1,merges:.init(items:[SimulatorStudy.mergeOffer],local:0),assets:.init(items:[SimulatorStudy.asset],local:0),reviewVersion:2,tool:nil,feed:mac,label:"Studio Mac",session:session,online:true,age:1,last:nil)]
        result.last=Date();result.deviceCheck=Date();result.liveChecked=Date()
        result.liveDesktop=result.desktopProgress.map(\.row)
        let source=LiveIndex.Source(source:"mac-"+mac,running:1,total:3,observed:SimulatorStudy.time,session:session)
        result.liveIndex=LiveIndex(runs:result.liveDesktop ?? [],total:3,sources:[source],revision:nil,observed:SimulatorStudy.time,hasMore:false,reset:false,next:nil)
        if ProcessInfo.processInfo.arguments.contains("--check-live-list") {
            result.liveIndex=LiveIndex(runs:result.liveDesktop ?? [],total:nil,sources:nil,revision:nil,observed:nil,hasMore:nil,reset:nil,next:nil)
            result.polledSessions=result.onlineSessions
        }
        return result
    }
}
#endif
