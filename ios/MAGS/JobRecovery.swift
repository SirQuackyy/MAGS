import Foundation

// The account service owns these jobs. Companion workflow IDs and checkpoint
// tasks are separate namespaces, even if their titles happen to match.
enum JobRecovery {
    enum Failure: LocalizedError {
        case invalid, stale, uncertain
        var errorDescription:String? {
            switch self {
            case .invalid:return "The recovery record could not be verified. Refresh to try again."
            case .stale:return "The job or desktop changed. Refresh to see who owns it now."
            case .uncertain:return "No acknowledgement arrived. Refresh to check the saved result before trying again."
            }
        }
    }
    static func uuid(_ value:String)->Bool {UUID(uuidString:value)?.uuidString.lowercased()==value}

    struct Target:Identifiable,Decodable,Equatable {
        let id,name:String
        let localProject:String?
        var label:String {name+" · "+String(id.prefix(6)).uppercased()}
    }
    struct Inventory:Decodable {
        let accountId:String
        let devices:[Target]
        func eligible(owner:String,project:String) throws -> [Target] {
            guard accountId==owner,uuid(owner),uuid(project),Set(devices.map(\.id)).count==devices.count,
                  devices.allSatisfy({uuid($0.id)}) else{throw Failure.invalid}
            return devices.filter{$0.localProject==project}.sorted{$0.label<$1.label}
        }
    }

    enum Repair:String,Decodable,Hashable {
        case job, outbox
        var label:String { self == .job ? "Retry cleanup" : "Retry delivery" }
    }
    // Reasons and actions are protocol codes, never provider-supplied prose.
    // A newer code can still be checked without enabling an unknown operation.
    struct RecoveryIssue:Decodable,Equatable {
        let scope,state,reason,action:String
        let attempts:Int
        let updatedAt,nextCheck:Int64?
        var title:String {
            switch scope {
            case "job":return "Worker cleanup"
            case "outbox":return "Queue delivery"
            case "effect":return "Provider receipt"
            default:return "Recovery"
            }
        }
        var explanation:String {
            switch reason {
            case "unexpected-definition":return "The worker’s identity needs verification."
            case "invalid-record":return "The saved recovery record could not be verified."
            case "throttled":return "The service reached a rate limit."
            case "access-denied":return "The service was denied access."
            case "service-unavailable":return "A required service did not respond."
            case "cleanup-failed":return "The service could not retire the worker."
            case "delivery-failed":return "The worker queue did not confirm delivery."
            case "verification-failed":return "The provider result could not be verified."
            case "awaiting-cleanup":return "Receipt verification is waiting for worker cleanup."
            case "awaiting-receipt":return "The service is waiting for the original provider receipt."
            case "verifying-receipt":return "The service is checking the saved result."
            case "awaiting-compatible-worker":return "A compatible worker is needed to verify the saved work."
            case "authorization-changed":return "The job’s original authorization changed."
            case "checkpoint-required":return "Recovery needs a verified project checkpoint."
            case "operator-required":return "The service cannot confirm a safe next step."
            case "uncertain-charge":return "The provider may already have accepted and billed this request."
            default:return "This version cannot verify the recovery reason."
            }
        }
        var safeMetadata:Bool {
            guard (0...9_007_199_254_740_991).contains(attempts),
                  [updatedAt,nextCheck].compactMap({$0}).allSatisfy({(1...253_402_300_799).contains($0)}),
                  ["job","outbox","effect"].contains(scope) else{return false}
            let general=["unexpected-definition","invalid-record","throttled","access-denied","service-unavailable"]
            let fallback=["job":"cleanup-failed","outbox":"delivery-failed","effect":"verification-failed"]
            let standard=general.contains(reason) || reason==fallback[scope]
            switch (state,action) {
            case ("NEEDS_REPAIR","retry-cleanup"),("NEEDS_REPAIR","retry-delivery"):
                return standard && !["access-denied","invalid-record","unexpected-definition"].contains(reason) &&
                    ((scope=="job" && action=="retry-cleanup") || (scope=="outbox" && action=="retry-delivery"))
            case ("NEEDS_REPAIR","check-authorization"):return reason=="access-denied"
            case ("NEEDS_REPAIR","contact-operator"):return standard
            case ("RETRYING","wait"),("RETRYING","refresh-status"):
                return (standard || (scope=="effect" && reason=="awaiting-receipt")) && (action != "wait" || nextCheck != nil)
            case ("CHECKING","wait"),("CHECKING","refresh-status"):
                return scope=="effect" && (action != "wait" || nextCheck != nil) &&
                    ["awaiting-cleanup","awaiting-receipt","verifying-receipt","awaiting-compatible-worker"].contains(reason)
            case ("BLOCKED","check-authorization"):return scope=="effect" && reason=="authorization-changed"
            case ("BLOCKED","review-provider"):return scope=="effect" && reason=="uncertain-charge"
            case ("BLOCKED","refresh-status"):return scope=="effect" && reason=="checkpoint-required"
            case ("BLOCKED","contact-operator"):return scope=="effect" && reason=="operator-required"
            default:return false
            }
        }
        var nextStep:String {
            guard safeMetadata else{return "Check status or ask an operator to verify this job ID."}
            switch action {
            case "retry-cleanup":return "Cleanup retires the worker without running this job again."
            case "retry-delivery":return "Delivery uses the existing queued job ID."
            case "wait":return "The service will check again."
            case "check-authorization":return "Review project access and the account connection."
            case "review-provider":return "Check provider billing and request history before starting another generation."
            case "contact-operator":return "Ask a service operator to review this job ID."
            default:return "Check status to see whether recovery can continue."
            }
        }
    }

    struct Record:Decodable,Identifiable,Equatable {
        let jobId,projectId,kind,mode,status:String
        let generation:Int
        let pickupProtocol,retryAfterGeneration:Int?
        let saved,dueAt:Int64?
        let device,waitReason,providerFailure,effectState,cleanupState,outboxState:String?
        let editorState,expiryReason:String?
        let editorRecovery,editorRecoveryReason:String?
        let editorRecoveryAt,editorSeen:Int64?
        let editorRecoveryAttempts:Int?
        let accountId,cleanupReason:String?
        let recoveryIssues:[RecoveryIssue]?
        let repairScopes:[String]?
        var issues:[RecoveryIssue] {recoveryIssues ?? []}
        var verifiedActions:Bool {
            let scopes=repairScopes ?? []
            return scopes.allSatisfy{Repair(rawValue:$0) != nil} && Set(scopes).count==scopes.count &&
                Set(issues.map(\.scope)).count==issues.count && issues.allSatisfy(\.safeMetadata)
        }
        var id:String {jobId}
        var name:String {
            switch kind {
            case "codex":return mode=="local" ? "Desktop coding task":"Cloud coding task"
            case "speech":return "Speech generation"
            case "mesh":return "3D generation"
            case "companion-native":return "Project worker"
            case "companion-preview":return "Preview"
            case "check":return "Service check"
            default:return "Account job"
            }
        }
        var uncertain:Bool {
            status=="UNCERTAIN" || effectState=="UNCERTAIN" ||
                issues.contains{$0.scope=="effect" && ($0.reason=="uncertain-charge" || $0.action=="review-provider")}
        }
        // Recovery polls observe the original Editor run. The parent worker can
        // already be terminal. Neither a poll nor a parked dispatch is a new run.
        var projectHeld:Bool {waitReason=="project-hold"}
        var editorPending:Bool {
            editorRecovery != nil || editorRecoveryReason != nil || editorRecoveryAt != nil || editorRecoveryAttempts != nil
        }
        var quarantined:Bool {editorState=="quarantined"}
        var statusOnly:Bool {projectHeld || editorPending || quarantined}
        private var pendingReason:String {
            guard editorRecovery=="PENDING" else{return "MAGS can’t verify the Unity recovery status."}
            switch editorRecoveryReason {
            case nil:return "MAGS is checking whether the original Unity run produced a result."
            case "awaiting-expiry":return "Unity can still start under the original reservation. MAGS will check again when it expires."
            case "live":return "Unity recently reported progress. MAGS is waiting for its result."
            case "awaiting-result":return "Unity accepted the work. MAGS is waiting for the original result."
            case "interrupted":return "Unity stopped reporting progress. The original run may still finish."
            case "legacy-unverified":return "The older Editor did not confirm whether it started. Ask an operator to check the original run."
            case "invalid-evidence":return "MAGS could not verify the saved Unity records. Ask an operator to check this job ID."
            case "transfer-unavailable":return "MAGS could not reach the saved Unity records. It will check again."
            case "not-assigned":return "No Unity Editor is assigned to this account. Ask an operator to check the assignment."
            default:return "MAGS can’t verify why the Unity result is pending."
            }
        }
        var recoveryNote:String? {
            if quarantined {
                return "An operator confirmed the original Unity Editor stopped. No result could be recovered. MAGS will not run it again automatically."
            }
            if projectHeld {
                if status=="QUEUED" {
                    return "Cloud work is on hold during a project handoff. The request is still queued. Keep this job and check its status after the handoff."
                }
                return "MAGS recorded a project hold. Check the current dispatch status before submitting more work."
            }
            if editorPending {return pendingReason+" Don’t start a second run."}
            switch editorState {
            case "finished":return "MAGS received the Unity result. Review the report for compilation and test outcomes."
            case "closed":return "The Unity reservation closed before the Editor started. This reservation produced no test result."
            default:return nil
            }
        }
        var editorTimeline:[String] {
            func stamp(_ value:Int64?)->String? {
                guard let value,(1...253_402_300_799).contains(value) else{return nil}
                return Date(timeIntervalSince1970:Double(value)).formatted(date:.abbreviated,time:.shortened)
            }
            var parts=[String]()
            if editorRecovery=="PENDING" && !quarantined {
                if let count=editorRecoveryAttempts,(0...1_000_000).contains(count) {
                    parts.append("Recovery checks · \(count)")
                }
                if let when=stamp(editorRecoveryAt) {parts.append("Last check "+when)}
                // dueAt is a reservation deadline for parked jobs. It is a
                // recovery check only while the Editor sweeper owns this row.
                if !projectHeld,let when=stamp(dueAt),let dueAt,dueAt>(editorRecoveryAt ?? 0) {
                    parts.append("Scheduled check "+when)
                }
            } else if !editorPending,["closed","finished","quarantined"].contains(editorState ?? ""),let when=stamp(editorSeen) {
                parts.append("Unity status updated "+when)
            }
            return parts
        }
        // Old services used the same interruption codes both before and after
        // starting work. Only a versioned response can distinguish those cases.
        enum Pickup {case offer, reviewRetry, unavailable}
        var pickup:Pickup? {
            guard !statusOnly,mode=="local",kind=="codex",status=="WAITING",effectState==nil,
                  generation>0,generation<Int.max,verifiedActions,issues.isEmpty,(repairScopes ?? []).isEmpty else{return nil}
            guard let device,uuid(device),pickupProtocol==nil || pickupProtocol==1 else{return .unavailable}
            if let prior=retryAfterGeneration, pickupProtocol != 1 || prior<1 || prior>=generation {return .unavailable}
            switch waitReason {
            case "declined","offer-timeout":return .offer
            case "interrupted","lease-lost":return pickupProtocol==1 ? .offer:.unavailable
            case "execution-unconfirmed":return pickupProtocol==1 ? .reviewRetry:.unavailable
            default:return .unavailable
            }
        }
        var canOffer:Bool {pickup == .offer}
        var canChooseDesktop:Bool {canOffer || pickup == .reviewRetry}
        var retryHistory:String? {
            guard mode=="local",let prior=retryAfterGeneration,prior>0,prior<generation else{return nil}
            return "A retry was approved. MAGS can no longer accept the earlier desktop’s result."
        }
        var safeRepairs:[Repair] {
            guard !statusOnly,verifiedActions,["cloud","api","subscription"].contains(mode),generation>0 else{return []}
            return (repairScopes ?? []).compactMap(Repair.init(rawValue:)).filter { scope in
                if recoveryIssues != nil {
                    guard let issue=issues.first(where:{$0.scope==scope.rawValue}),issue.state=="NEEDS_REPAIR",
                          issue.action==(scope == .job ? "retry-cleanup":"retry-delivery") else{return false}
                    if scope == .job,let cleanupReason,cleanupReason != issue.reason {return false}
                }
                switch scope {
                case .job:return cleanupState=="NEEDS_REPAIR" && ["EXPIRED","FAILED","COMPLETE"].contains(status) &&
                    !["invalid-record","unexpected-definition","access-denied"].contains(cleanupReason ?? "")
                case .outbox:return outboxState=="NEEDS_REPAIR" && !uncertain && status=="QUEUED" &&
                    effectState==nil && !issues.contains(where:{$0.scope=="effect"})
                }
            }
        }
        private var editorTitle:String? {
            if editorPending {return editorRecovery=="PENDING" ? "Checking Unity result":"Unity result unconfirmed"}
            switch editorState {
            case "finished":return "Unity result received"
            case "closed":return "Unity reservation closed"
            default:return nil
            }
        }
        var title:String {
            if uncertain {return "Provider result unconfirmed"}
            if quarantined {return "Unity stopped · no result recovered"}
            if projectHeld {return status=="QUEUED" ? "Queued · project on hold":"Project hold · check dispatch"}
            if let result=editorTitle {
                switch status {
                case "FAILED":return "Job failed · "+result
                case "EXPIRED":return "Worker expired · "+result
                case "COMPLETE":return editorPending || editorState=="closed" ? result:"Job complete · "+result
                default:return result
                }
            }
            if status=="RUNNING" {
                if editorState=="queued" { return "Waiting for the Unity Editor" }
                if editorState=="running" { return "Unity checks in progress" }
                if editorState=="interrupted" { return "Unity stopped responding" }
            }
            if pickup == .reviewRetry {return "Desktop result unconfirmed"}
            if pickup == .unavailable {return "Check the original desktop"}
            if canOffer {return "Choose a desktop"}
            if cleanupState=="NEEDS_REPAIR" {return "Cleanup needs attention"}
            if outboxState=="NEEDS_REPAIR" {return "Delivery needs attention"}
            switch status {
            case "LOCAL":return "Waiting for desktop consent"
            case "EXPIRED":return "Worker disconnected"
            case "COMPLETE":return "Complete"
            case "LAUNCHED","STARTING":return "Starting"
            case "WAITING","RUNNING","FAILED","QUEUED","CANCELLED","DECLINED":return status.capitalized
            default:return "Check job status"
            }
        }
        var guidance:String {
            if uncertain {return "The provider may have accepted this request. Check its record before starting any new generation. MAGS will not resubmit it here."}
            if statusOnly {return recoveryNote ?? ""}
            if pickup == .reviewRetry {
                return "The original desktop may have changed files or used paid services. Reopen MAGS there and check status first. A retry could duplicate changes or charges."
            }
            if pickup == .unavailable {
                return "This service hasn’t verified whether work started. Check the original desktop for a saved result and refresh after the service is updated."
            }
            if canOffer {
                switch waitReason {
                case "declined":return "The desktop declined the request. Choose another available desktop."
                case "offer-timeout":return "The desktop did not accept in time. No execution started on this offer."
                case "interrupted","lease-lost":return "The desktop disconnected before starting this attempt. Choose an available desktop to pick it up."
                default:return "An available desktop must accept before work starts."
                }
            }
            if cleanupState=="NEEDS_REPAIR" {return safeRepairs.contains(.job) ? "Retire expired worker resources. This leaves the job result unchanged.":"An operator must verify the worker resources before cleanup."}
            if outboxState=="NEEDS_REPAIR" {return safeRepairs.contains(.outbox) ? "The service could not deliver this queued request. Resend the existing job ID to the worker queue.":"Check the saved delivery and job state with an operator."}
            if status=="LOCAL" {return "Confirm this request in the selected desktop’s local executor."}
            switch effectState {
            case "SUBMITTING","SUBMITTED","COLLECTING":return "The service is checking the existing provider request."
            case "REJECTED":return "The provider rejected this request. Review the account connection and limits."
            case "COMMITTED":return "The provider result was saved."
            default:break
            }
            if let issue = unityIssue(providerFailure) { return issue }
            if status=="EXPIRED" && expiryReason=="launch-timeout" {return "The worker never confirmed startup. Check service capacity before retrying."}
            switch providerFailure {
            case "openai-authentication","openai-permission":return "Check the provider key and project permissions in Account."
            case "openai-model":return "Check the selected model and its availability in Account."
            case "openai-billing","openai-rate":return "Review provider billing and rate limits before retrying."
            default:break
            }
            if status=="EXPIRED" {return "The worker lost its lease. Review the saved progress in Workflows before starting more work."}
            return ""
        }
        func validate(_ project:String,owner:String?=nil) throws {
            guard projectId==project,uuid(project),uuid(jobId),device.map(uuid) != false,
                  owner.map(uuid) != false,accountId.map(uuid) != false,
                  accountId==nil || owner==accountId,
                  generation>0,generation<Int.max,issues.count<=8,(repairScopes ?? []).count<=8 else{throw Failure.invalid}
        }
    }
    struct Page:Decodable {
        let jobs:[Record]
        let next:String?
        // Count the actual server pages including sparse attention pages.
        // This field comes from the local reader, never from the wire.
        var reads=1
        private enum CodingKeys:String,CodingKey {case jobs,next}
    }
    // Refresh exactly the displayed window, one directory read at a time.
    // Keep the existing list in place until the entire window is verified.
    // A switch, explicit check, action or manual pagination retires the scan.
    struct Scan {
        let project,owner:String
        let attention:Bool
        let epoch:UUID
        let depth:Int
        private(set) var cursor:String?
        private var seen=Set<String>()
        private var ids=Set<String>()
        private var rows=[Record]()
        private var reads=0
        init(project:String,owner:String,attention:Bool,epoch:UUID,depth:Int) {
            self.project=project;self.owner=owner;self.attention=attention;self.epoch=epoch;self.depth=depth
        }
        mutating func accept(_ page:Page,prior:[Record],project:String,owner:String,attention:Bool,epoch:UUID)throws -> Page? {
            guard self.project==project,self.owner==owner,self.attention==attention,self.epoch==epoch,
                  reads<depth,page.reads==1,page.jobs.count<=40 else{throw Failure.stale}
            let old=Dictionary(prior.map{($0.id,$0)},uniquingKeysWith:{first,_ in first})
            for row in page.jobs {
                try row.validate(project,owner:owner)
                guard ids.insert(row.id).inserted else{throw Failure.invalid}
                if let before=old[row.id] {
                    guard before.kind==row.kind,before.mode==row.mode,row.generation>=before.generation,
                          row.generation>before.generation || (row.saved ?? 0)>=(before.saved ?? 0) else{throw Failure.stale}
                }
            }
            if let next=page.next {guard seen.insert(next).inserted else{throw Failure.invalid}}
            rows+=page.jobs
            reads+=1
            cursor=page.next
            guard reads==depth || cursor==nil else{return nil}
            return Page(jobs:rows,next:cursor,reads:reads)
        }
    }
    enum Action:Equatable {
        case offer(Target)
        case retryAfterReview(Target)
        case repair(Repair)
        var desktop:Target? {
            switch self {
            case .offer(let target),.retryAfterReview(let target):return target
            case .repair:return nil
            }
        }
        var title:String {
            switch self {
            case .offer(let target):return "Offer to "+target.label
            case .retryAfterReview(let target):return "Authorize retry on "+target.label
            case .repair(let scope):return scope.label
            }
        }
        func explanation(previous:String)->String {
            switch self {
            case .offer(let target):
                return "Send this existing request to "+target.label+"? The desktop must accept before it starts."
            case .retryAfterReview(let target):
                return previous+" may already have changed files or used paid services. Retrying on "+target.label+" could duplicate changes or charges. Once the new offer is accepted by MAGS, the original desktop can no longer submit its saved result."
            case .repair(.job):
                return "Schedule worker cleanup for this job? This leaves the saved result unchanged. It does not retry a provider request or resolve a charge."
            case .repair(.outbox):
                return "Schedule delivery of this queued job using its existing ID? A worker can start it once it is delivered."
            }
        }
    }
    typealias Request = @MainActor (String,[String:Any]?) async throws -> [String:Any]
    static func decode<T:Decodable>(_ json:[String:Any]) throws -> T {
        try JSONDecoder().decode(T.self,from:JSONSerialization.data(withJSONObject:json))
    }
    @MainActor static func read(project:String,attention:Bool,cursor:String?,owner:String?=nil,maxPages:Int=4,send:Request) async throws -> Page {
        guard uuid(project),owner.map(uuid) != false,(1...4).contains(maxPages) else{throw Failure.invalid}
        var known=Set<String>(),next=cursor
        for count in 1...maxPages {
            var body:[String:Any]=["limit":40,"needsAttention":attention]
            if let next {
                guard known.insert(next).inserted else{throw Failure.invalid}
                body["cursor"]=next
            }
            try Task.checkCancellation()
            var page:Page=try decode(await send("jobs/page",body))
            page.reads=count
            try Task.checkCancellation()
            guard page.jobs.count<=40,Set(page.jobs.map(\.id)).count==page.jobs.count else{throw Failure.invalid}
            for item in page.jobs {try item.validate(project,owner:owner)}
            if let token=page.next {
                guard !token.isEmpty,token.utf8.count<=8192,!known.contains(token) else{throw Failure.invalid}
            }
            if !page.jobs.isEmpty || page.next==nil {return page}
            next=page.next
        }
        return Page(jobs:[],next:next,reads:maxPages)
    }
    // This path never fetches a result blob or triggers a repair. The
    // generation may advance during a read, but it must never go backwards.
    @MainActor static func status(_ row:Record,project:String,owner:String?=nil,send:Request) async throws -> Record {
        try row.validate(project,owner:owner)
        try Task.checkCancellation()
        let found:Record=try decode(await send("jobs/"+row.jobId+"/status",nil))
        try Task.checkCancellation()
        try found.validate(project,owner:owner)
        guard found.id==row.id,found.kind==row.kind,found.mode==row.mode,
              found.generation>=row.generation else{throw Failure.stale}
        return found
    }

    enum Outcome {case changed,scheduled,offered,unconfirmed}
    struct Checked {let row:Record;let outcome:Outcome}
    private struct Receipt:Decodable {
        let scheduled:Bool?
        let scope,status,device,jobId,projectId,accountId:String?
        let generation,retryAfterGeneration:Int?
        static func matches(_ raw:[String:Any],row:Record,owner:String?,action:Action)->Bool {
            guard let reply:Receipt=try? decode(raw),
                  raw["jobId"]==nil || reply.jobId==row.jobId,
                  raw["projectId"]==nil || reply.projectId==row.projectId,
                  raw["accountId"]==nil || (owner != nil && reply.accountId==owner) else{return false}
            switch action {
            case .repair(let scope):
                return reply.scheduled==true && reply.scope==scope.rawValue &&
                    (raw["generation"]==nil || reply.generation==row.generation)
            case .offer(let target),.retryAfterReview(let target):
                guard reply.status=="LOCAL",reply.generation==row.generation+1,reply.device==target.id else{return false}
                if case .retryAfterReview=action {return reply.retryAfterGeneration==row.generation}
                return raw["retryAfterGeneration"]==nil || reply.retryAfterGeneration==row.retryAfterGeneration
            }
        }
    }
    @MainActor static func perform(_ row:Record,to action:Action,project:String,owner:String?=nil,send:Request) async throws -> Checked {
        try row.validate(project,owner:owner)
        var body:[String:Any]=["generation":row.generation]
        let path="jobs/"+row.jobId
        let route:String
        switch action {
        case .offer(let target),.retryAfterReview(let target):
            guard uuid(target.id),target.localProject==project else{throw Failure.stale}
            if case .retryAfterReview=action {
                guard row.pickup == .reviewRetry else{throw Failure.stale}
                body["confirmRetry"]=true
            } else {
                guard row.canOffer else{throw Failure.stale}
            }
            body["device"]=target.id
            route=path+"/offer"
        case .repair(let scope):
            guard row.safeRepairs.contains(scope) else{throw Failure.stale}
            body["scope"]=scope.rawValue
            route=path+"/repair"
        }
        // Compare the full decision shown to the user, including the issue
        // reason, action and timing which can change within one generation.
        let current=try await status(row,project:project,owner:owner,send:send)
        guard current==row else{return Checked(row:current,outcome:.changed)}
        try Task.checkCancellation()
        let reply:[String:Any]?
        do {reply=try await send(route,body)}
        catch Issue.conflict where action.desktop != nil {
            // A saved result or another phone may have won after preflight.
            // Read its outcome. Never attribute the other phone’s action to us.
            let fresh=try await status(row,project:project,owner:owner,send:send)
            return Checked(row:fresh,outcome:fresh==row ? .unconfirmed:.changed)
        }
        catch let error as URLError {
            guard error.code != .cancelled else{throw CancellationError()}
            reply=nil
        } catch Issue.server(let code) where code>=500 {reply=nil}
        try Task.checkCancellation()
        // At most one mutation. A transport timeout can only trigger a scoped
        // status read, never another submission, repair or paid attempt.
        let fresh:Record
        do {fresh=try await status(row,project:project,owner:owner,send:send)}
        catch is CancellationError {throw CancellationError()}
        catch {throw Failure.uncertain}
        let matches=reply.map{Receipt.matches($0,row:row,owner:owner,action:action)} ?? false
        switch action {
        case .offer(let target),.retryAfterReview(let target):
            // A target and generation alone do not prove a server understood
            // the risk confirmation. Require its durable marker after a lost ACK.
            let expectedRetry=row.pickup == .reviewRetry ? row.generation:row.retryAfterGeneration
            let offered=fresh.generation==row.generation+1 && fresh.device==target.id &&
                fresh.retryAfterGeneration==expectedRetry &&
                ["LOCAL","RUNNING","COMPLETE","FAILED"].contains(fresh.status) && (reply==nil || matches)
            return Checked(row:fresh,outcome:offered ? .offered:.unconfirmed)
        case .repair(let scope):
            let state=scope == .job ? fresh.cleanupState:fresh.outboxState
            let scheduled=matches && fresh.generation==row.generation && state != "NEEDS_REPAIR"
            return Checked(row:fresh,outcome:scheduled ? .scheduled:.unconfirmed)
        }
    }
    @MainActor static func change(_ row:Record,to action:Action,send:Request) async throws -> Record {
        let result=try await perform(row,to:action,project:row.projectId,send:send)
        switch result.outcome {
        case .scheduled,.offered:return result.row
        case .changed:throw Failure.stale
        case .unconfirmed:throw Failure.uncertain
        }
    }
}

#if !JOB_RECOVERY_TEST
import SwiftUI

struct JobRecoveryLink:View {
    @EnvironmentObject private var account:AccountCloud
    @EnvironmentObject private var studio:Studio
    var body:some View {
        if let owner=account.owner,let project=studio.profile?.projectID,account.workspace===studio {
            NavigationLink { JobRecoveryList(owner:owner,project:project).id(owner+"/"+project) } label:{
                Label("Account job recovery",systemImage:"arrow.clockwise.icloud")
            }.accessibilityIdentifier("jobs.recovery")
        }
    }
}

private struct JobRecoveryList:View {
    let owner,project:String
    @EnvironmentObject private var account:AccountCloud
    @EnvironmentObject private var studio:Studio
    @Environment(\.scenePhase) private var phase
    @State private var items=[JobRecovery.Record]()
    @State private var targets=[JobRecovery.Target]()
    @State private var next:String?
    @State private var attention=true
    @State private var checked:Date?
    @State private var confirmed=Set<String>()
    @State private var statusTimes=[String:Date]()
    @State private var note:String?
    @State private var targetError=false
    @State private var loading=false
    @State private var sending:String?
    @State private var epoch=UUID()
    @State private var decision:Decision?
    @State private var passive:JobRecovery.Scan?
    @State private var observing:UUID?
    @State private var visibleDepth=1
    @State private var lastProbe:ContinuousClock.Instant?
    @State private var lastTargets:ContinuousClock.Instant?
    @State private var delayed=false
    private struct Decision:Identifiable {
        let row:JobRecovery.Record
        let action:JobRecovery.Action
        var id:String {row.id}
    }
    private var current:Bool {
        account.owner==owner && account.workspace===studio && studio.profile?.projectID==project
    }
    private var request:JobRecovery.Request {
        // A single read, or the preflight, write and receipt check of one action.
        let token=epoch,trace=CompanionTrace()
        return {path,body in
            try Task.checkCancellation()
            guard current,phase == .active,epoch==token else{throw Issue.stale}
            let value=try await account.projectRequest(project,owner,path,body,trace:trace)
            try Task.checkCancellation()
            guard current,phase == .active,epoch==token else{throw Issue.stale}
            return value
        }
    }
    private func cancelScan() {
        observing=nil
        passive=nil
    }
    private func invalidate() {
        cancelScan()
        delayed=false
        lastProbe=nil;lastTargets=nil
        epoch=UUID()
        decision=nil
        loading=false
        sending=nil
        confirmed=[]
        checked=nil
        statusTimes=[:]
        targets=[]
    }
    private func message(_ error:Error)->String {
        switch error {
        case Issue.server(403):return "This device no longer has permission to recover jobs."
        case Issue.server(404):return "Job recovery is unavailable on this service version."
        case Issue.server(503):return "The service is temporarily unavailable. Pull down to refresh."
        default:return error.localizedDescription
        }
    }
    private func desktopName(_ id:String?)->String {
        guard let id else{return "The original desktop"}
        return targets.first{$0.id==id}?.label ?? ("Desktop · "+String(id.prefix(6)).uppercased())
    }
    private func refreshTargets(_ token:UUID) async {
        do {
            let found=try await account.recoveryTargets(project,owner:owner)
            try Task.checkCancellation()
            guard current,epoch==token else{return}
            targetError=false
            targets=found
            lastTargets = .now
        } catch {
            guard current,epoch==token,!Task.isCancelled else{return}
            targetError=true
            targets=[]
        }
    }
    private func observe() async {
        guard current,phase == .active,!Task.isCancelled,sending==nil,!loading,
              decision==nil,observing==nil else{return}
        if let lastProbe,lastProbe.duration(to:.now) < (delayed ? .seconds(30):.seconds(3)) {return}
        let token=epoch,filter=attention,id=UUID()
        var scan=passive ?? JobRecovery.Scan(project:project,owner:owner,attention:filter,epoch:token,depth:visibleDepth)
        observing=id;lastProbe = .now
        defer {if observing==id {observing=nil}}
        do {
            let page=try await JobRecovery.read(project:project,attention:filter,cursor:scan.cursor,owner:owner,maxPages:1,send:request)
            guard current,phase == .active,!Task.isCancelled,epoch==token,observing==id,
                  decision==nil,sending==nil,!loading,attention==filter else{return}
            guard let fresh=try scan.accept(page,prior:items,project:project,owner:owner,attention:attention,epoch:epoch) else {
                passive=scan
                return
            }
            passive=nil
            // An automatic check must not restore controls after an ambiguous
            // write. The user must check that row or refresh explicitly.
            let unconfirmed=Set(items.map(\.id)).subtracting(confirmed)
            let ids=Set(fresh.jobs.map(\.id))
            confirmed=ids.subtracting(unconfirmed)
            statusTimes=statusTimes.filter{ids.contains($0.key)}
            items=fresh.jobs
            next=fresh.next
            visibleDepth=fresh.reads
            checked=Date();delayed=false
            if !items.contains(where:\.canChooseDesktop) {targets=[];targetError=false;lastTargets=nil}
            else if lastTargets.map({$0.duration(to:.now) >= .seconds(45)}) ?? true {
                await refreshTargets(token)
            }
        } catch {
            guard current,phase == .active,!Task.isCancelled,epoch==token,observing==id else{return}
            passive=nil
            delayed=true
        }
    }
    private func refresh(more:Bool=false) async {
        guard current,phase == .active,sending==nil,(!more || (next != nil && !loading)) else{return}
        cancelScan()
        lastProbe = .now
        let token=UUID()
        epoch=token
        loading=true
        note=nil
        decision=nil
        let filter=attention
        defer {if epoch==token {loading=false}}
        do {
            let page=try await JobRecovery.read(project:project,attention:filter,cursor:more ? next:nil,owner:owner,send:request)
            try Task.checkCancellation()
            guard current,epoch==token,attention==filter else{return}
            let prior=Dictionary(uniqueKeysWithValues:items.map{($0.id,$0.generation)})
            guard page.jobs.allSatisfy({$0.generation >= (prior[$0.id] ?? 0)}) else{throw JobRecovery.Failure.stale}
            var known=Set(page.jobs.map(\.id))
            let rows=more ? items.filter{known.insert($0.id).inserted}+page.jobs : page.jobs
            if rows.contains(where:\.canChooseDesktop) {
                await refreshTargets(token)
                guard current,epoch==token,attention==filter,!Task.isCancelled else{return}
            } else {targets=[];targetError=false}
            items=rows
            visibleDepth=(more ? visibleDepth:0)+page.reads
            delayed=false
            if !more {confirmed=[];statusTimes=[:]}
            confirmed.formUnion(page.jobs.map(\.id))
            checked=Date()
            next=page.next
        } catch {
            if !Task.isCancelled,current,epoch==token {note=message(error);checked=nil;confirmed=[];targets=[]}
        }
    }
    private func check(_ row:JobRecovery.Record) async {
        guard current,phase == .active,sending==nil,!loading,items.contains(row) else{return}
        cancelScan()
        let token=epoch
        decision=nil
        sending=row.id
        note=nil
        defer {if epoch==token {sending=nil}}
        do {
            let fresh=try await JobRecovery.status(row,project:project,owner:owner,send:request)
            guard current,token==epoch,items.contains(row) else{return}
            items=items.map{$0.id==fresh.id ? fresh:$0}
            confirmed.insert(fresh.id)
            statusTimes[fresh.id]=Date()
            // A running job may have become available since the last list read.
            if fresh.canChooseDesktop {await refreshTargets(token)}
            guard current,epoch==token,!Task.isCancelled else{return}
            note=fresh.uncertain ? "Status checked. The provider result is still unconfirmed. No request was resubmitted.":"Status checked. "+fresh.title+"."
        } catch {
            guard current,token==epoch else{return}
            confirmed.remove(row.id)
            note=message(error)
        }
    }
    private func apply(_ choice:Decision) async {
        guard current,phase == .active,sending==nil,!loading,confirmed.contains(choice.row.id),items.contains(choice.row) else{return}
        cancelScan()
        let token=epoch
        sending=choice.row.jobId
        note=nil
        defer {if epoch==token {sending=nil}}
        do {
            if let target=choice.action.desktop {
                let live=try await account.recoveryTargets(project,owner:owner)
                guard live.contains(target) else{throw JobRecovery.Failure.stale}
            }
            guard current,phase == .active,token==epoch else{throw Issue.stale}
            let result=try await JobRecovery.perform(choice.row,to:choice.action,project:project,owner:owner,send:request)
            guard current,token==epoch,items.contains(choice.row) else{return}
            items=items.map{$0.jobId==result.row.jobId ? result.row:$0}
            statusTimes[result.row.id]=Date()
            switch result.outcome {
            case .changed:
                note="The job changed. Review the updated status before deciding again."
                if result.row.canChooseDesktop {await refreshTargets(token)}
            case .offered:note="Desktop offer confirmed. "+result.row.title+"."
            case .scheduled:note="Recovery scheduled. Check status for progress."
            case .unconfirmed:
                confirmed.remove(result.row.id)
                note="The service did not confirm this action. The latest status is shown. Check status before deciding again."
            }
        } catch {
            guard current,token==epoch else{return}
            note=message(error)
            confirmed.remove(choice.row.id)
        }
    }
    @ViewBuilder private func recoveryDetail(_ issue:JobRecovery.RecoveryIssue,statusOnly:Bool)->some View {
        VStack(alignment:.leading,spacing:4) {
            Text(issue.title).font(.subheadline.bold())
            Text(issue.explanation).font(.subheadline)
            if !statusOnly || !["retry-cleanup","retry-delivery"].contains(issue.action) {
                Text(issue.nextStep).font(.subheadline).foregroundStyle(.secondary)
            }
            if issue.safeMetadata {
                if issue.attempts>0 {Text("Attempts so far · \(issue.attempts)").font(.caption)}
                if let stamp=issue.updatedAt {
                    Text("Updated "+Date(timeIntervalSince1970:Double(stamp)).formatted(date:.abbreviated,time:.shortened)).font(.caption)
                }
                if let stamp=issue.nextCheck {
                    Text("Next check "+Date(timeIntervalSince1970:Double(stamp)).formatted(date:.abbreviated,time:.shortened)).font(.caption)
                }
            }
        }.frame(maxWidth:.infinity,alignment:.leading).accessibilityElement(children:.combine)
    }
    @ViewBuilder private func cell(_ row:JobRecovery.Record)->some View {
        VStack(alignment:.leading,spacing:8){
            HStack {
                Text(row.name).font(.headline)
                Spacer()
                if sending==row.id {ProgressView()}
                else if let saved=row.saved {Text(Date(timeIntervalSince1970:Double(saved)),style:.relative).font(.caption).foregroundStyle(.secondary)}
            }
            Text(row.title).font(.subheadline.bold()).foregroundStyle(row.uncertain || row.quarantined || row.pickup == .reviewRetry ? Color.orange:Color.primary)
            if !row.guidance.isEmpty && (row.issues.isEmpty || row.uncertain || row.canOffer || row.statusOnly) {Text(row.guidance).font(.subheadline)}
            if let note=row.recoveryNote,note != row.guidance {Text(note).font(.subheadline)}
            ForEach(row.editorTimeline,id:\.self) {line in Text(line).font(.caption).foregroundStyle(.secondary)}
            ForEach(row.issues.indices,id:\.self) {i in recoveryDetail(row.issues[i],statusOnly:row.statusOnly)}
            if !row.verifiedActions {
                Text("This version cannot verify all recovery steps. Only status checks are available.").font(.caption).foregroundStyle(.orange)
            }
            if let history=row.retryHistory {Text(history).font(.caption).foregroundStyle(.secondary)}
            if let device=row.device {
                Text(desktopName(device)).font(.caption).foregroundStyle(.secondary)
            }
            Text(row.jobId).font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
            HStack {
                Button {Task {await check(row)}} label:{Label("Check status",systemImage:"arrow.clockwise")}
                    .buttonStyle(.borderless).accessibilityIdentifier("recovery.check."+row.id)
                if let when=statusTimes[row.id] {
                    Text(when,style:.relative).font(.caption).foregroundStyle(.secondary)
                }
            }
            if row.canChooseDesktop && confirmed.contains(row.id) {
                if targetError {
                    Text("Desktop availability could not be verified. Pull down to refresh.").font(.caption).foregroundStyle(.orange)
                } else if targets.isEmpty {
                    Text("Open a local executor for this project on a desktop, then refresh.").font(.caption).foregroundStyle(.secondary)
                } else {
                    Menu {
                        ForEach(targets) {target in
                            Button(target.label){
                                let action:JobRecovery.Action = row.pickup == .reviewRetry ? .retryAfterReview(target):.offer(target)
                                decision=Decision(row:row,action:action)
                            }
                        }
                    } label:{Label(row.pickup == .reviewRetry ? "Review retry on desktop":"Choose desktop",systemImage:"desktopcomputer")}
                    .buttonStyle(.borderless).accessibilityIdentifier("recovery.desktop."+row.id)
                }
            }
            if confirmed.contains(row.id) {
                ForEach(row.safeRepairs,id:\.self) {scope in
                    Button(scope.label){decision=Decision(row:row,action:.repair(scope))}.buttonStyle(.borderless)
                }
            }
        }.padding(.vertical,5).disabled(sending != nil || loading || !current || phase != .active)
    }
    var body:some View {
        List {
            if current {
                Picker("Job filter",selection:$attention){
                    Text("Needs attention").tag(true)
                    Text("All jobs").tag(false)
                }.pickerStyle(.segmented).disabled(sending != nil)
                if let note {Text(note).font(.subheadline).textSelection(.enabled)}
                if let checked {Text("Checked "+checked.formatted(date:.omitted,time:.shortened)).font(.caption).foregroundStyle(.secondary)}
                if delayed {Label("Showing the last check. The service hasn’t confirmed a new update yet.",systemImage:"wifi.exclamationmark").foregroundStyle(.orange)}
                if loading {ProgressView("Checking account jobs…")}
                if checked != nil && !delayed && !loading && items.isEmpty && next==nil {
                    ContentUnavailableView(attention ? "No jobs need attention":"No account jobs",systemImage:"checkmark.circle")
                }
                ForEach(items) {row in cell(row)}
                if next != nil {
                    Button("More jobs"){Task{await refresh(more:true)}}.disabled(loading || sending != nil)
                }
            } else {Text("Open the project again to check its jobs.")}
        }
        .navigationTitle("Job recovery")
        .toolbar {
            Button {Task {await refresh()}} label:{Label("Refresh",systemImage:"arrow.clockwise")}
                .disabled(loading || sending != nil || !current)
        }
        .refreshable {await refresh()}
        .onChange(of:phase) {_,value in if value != .active {invalidate()} }
        .onChange(of:current) {_,valid in if !valid {invalidate()} }
        .onDisappear {invalidate()}
        .onChange(of:studio.activityHint) {_,_ in
            guard phase == .active,current else{return}
            Task {await observe()}
        }
        .task(id:"\(current)-\(phase == .active)-\(attention)") {
            guard phase == .active,current else{return}
            if sending==nil {items=[];checked=nil;next=nil;targets=[];confirmed=[];statusTimes=[:];decision=nil}
            await refresh()
            while !Task.isCancelled && current && phase == .active {
                let delay=delayed ? 30 : (passive != nil ? 3 : (items.isEmpty ? 20:12))
                do {try await Task.sleep(for:.seconds(delay))} catch {return}
                await observe()
            }
        }
        .confirmationDialog("Confirm recovery",isPresented:Binding(get:{decision != nil},set:{if !$0 {decision=nil}}),
                            titleVisibility:.visible,presenting:decision) {choice in
            if case .retryAfterReview=choice.action {
                Button("Check for saved result"){Task{await check(choice.row)}}
                Button(choice.action.title,role:.destructive){Task{await apply(choice)}}
            } else {
                Button(choice.action.title){Task{await apply(choice)}}
            }
            Button("Cancel",role:.cancel){}
        } message:{choice in
            Text(choice.action.explanation(previous:desktopName(choice.row.device)))
        }
    }
}
#endif
