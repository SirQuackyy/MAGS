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
    struct Record:Decodable,Identifiable,Equatable {
        let jobId,projectId,kind,mode,status:String
        let generation:Int
        let saved,dueAt:Int64?
        let device,waitReason,providerFailure,effectState,cleanupState,outboxState:String?
        let editorState,expiryReason:String?
        let repairScopes:[Repair]?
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
        var uncertain:Bool {status=="UNCERTAIN" || effectState=="UNCERTAIN"}
        var canOffer:Bool {
            mode=="local" && kind=="codex" && status=="WAITING" && effectState==nil && generation>0
        }
        var safeRepairs:[Repair] {
            (repairScopes ?? []).filter { scope in
                switch scope {
                case .job:return cleanupState=="NEEDS_REPAIR"
                case .outbox:return outboxState=="NEEDS_REPAIR" && !uncertain && status=="QUEUED" && effectState==nil
                }
            }
        }
        var title:String {
            if uncertain {return "Provider result unconfirmed"}
            if status=="RUNNING" {
                if editorState=="queued" { return "Waiting for the Unity Editor" }
                if editorState=="running" { return "Unity checks in progress" }
                if editorState=="interrupted" { return "Unity stopped responding" }
            }
            if canOffer {return "Choose a desktop"}
            if cleanupState=="NEEDS_REPAIR" {return "Cleanup needs attention"}
            if outboxState=="NEEDS_REPAIR" {return "Delivery needs attention"}
            switch status {
            case "LOCAL":return "Waiting for desktop consent"
            case "EXPIRED":return "Worker disconnected"
            case "COMPLETE":return "Complete"
            case "LAUNCHED","STARTING":return "Starting"
            default:return status.replacingOccurrences(of:"_",with:" ").capitalized
            }
        }
        var guidance:String {
            if uncertain {return "The provider may have accepted this request. Check its record before starting any new generation. MAGS will not resubmit it here."}
            if canOffer {
                switch waitReason {
                case "declined":return "The desktop declined the request. Choose another available desktop."
                case "offer-timeout":return "The desktop did not accept in time. No execution started on this offer."
                case "interrupted","lease-lost":return "The desktop stopped reporting before a result was confirmed. Check for local work before offering the same job again."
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
            if status=="EXPIRED" {return "The worker lost its lease. Review the saved progress in Runs before starting more work."}
            return ""
        }
        func validate(_ project:String) throws {
            guard projectId==project,uuid(project),uuid(jobId),device.map(uuid) != false,
                  generation>0,generation<Int.max,Set(repairScopes ?? []).count==(repairScopes ?? []).count else{throw Failure.invalid}
        }
    }
    struct Page:Decodable {
        let jobs:[Record]
        let next:String?
        var legacy:Bool = false
        enum CodingKeys:String,CodingKey { case jobs,next }
    }
    enum Action:Equatable {
        case offer(Target)
        case repair(Repair)
        var title:String {
            switch self {
            case .offer(let target):return "Offer to "+target.label
            case .repair(let scope):return scope.label
            }
        }
    }
    typealias Request = @MainActor (String,[String:Any]?) async throws -> [String:Any]
    static func decode<T:Decodable>(_ json:[String:Any]) throws -> T {
        try JSONDecoder().decode(T.self,from:JSONSerialization.data(withJSONObject:json))
    }
    @MainActor static func read(project:String,attention:Bool,cursor:String?,send:Request) async throws -> Page {
        var known=Set<String>(),next=cursor
        for _ in 0..<4 {
            var body:[String:Any]=["limit":40,"needsAttention":attention]
            if let next {
                guard known.insert(next).inserted else{throw Failure.invalid}
                body["cursor"]=next
            }
            let page:Page
            do {page=try decode(await send("jobs/page",body))}
            catch Issue.server(let code) where next==nil && [400,404,405].contains(code) {
                // A pre-pagination service treats "page" as an invalid UUID.
                // Its list has no generation-fenced offer or cleanup API.
                try Task.checkCancellation()
                let legacy:Page=try decode(await send("jobs",nil))
                guard legacy.next==nil,Set(legacy.jobs.map(\.id)).count==legacy.jobs.count else{throw Failure.invalid}
                for item in legacy.jobs {try item.validate(project)}
                let jobs=legacy.jobs.filter { row in
                    !attention || row.uncertain || row.cleanupState=="NEEDS_REPAIR" ||
                    row.outboxState=="NEEDS_REPAIR" || !["COMPLETE","SUCCEEDED","CANCELLED","RUNNING","STARTING","LAUNCHED","QUEUED"].contains(row.status)
                }
                return Page(jobs:jobs,next:nil,legacy:true)
            }
            guard page.jobs.count<=40,Set(page.jobs.map(\.id)).count==page.jobs.count else{throw Failure.invalid}
            for item in page.jobs {try item.validate(project)}
            if let token=page.next {
                guard !token.isEmpty,token.utf8.count<=8192,!known.contains(token) else{throw Failure.invalid}
            }
            if !page.jobs.isEmpty || page.next==nil {return page}
            next=page.next
        }
        return Page(jobs:[],next:next)
    }
    @MainActor static func change(_ row:Record,to action:Action,send:Request) async throws -> Record {
        try row.validate(row.projectId)
        let path="jobs/"+row.jobId
        func latest() async throws -> Record {
            let value:Record=try decode(await send(path+"/status",nil))
            try value.validate(row.projectId)
            guard value.jobId==row.jobId else {throw Failure.invalid}
            return value
        }
        let current=try await latest()
        guard current.generation==row.generation,current.status==row.status,current.device==row.device else{throw Failure.stale}
        var body:[String:Any]=["generation":row.generation]
        let route:String
        switch action {
        case .offer(let target):
            guard row.canOffer,current.canOffer,uuid(target.id),target.localProject==row.projectId else{throw Failure.stale}
            body["device"]=target.id
            route=path+"/offer"
        case .repair(let scope):
            guard row.safeRepairs.contains(scope),current.safeRepairs.contains(scope) else{throw Failure.stale}
            body["scope"]=scope.rawValue
            route=path+"/repair"
        }
        try Task.checkCancellation()
        // A lost acknowledgement is checked against the actual owner and
        // generation. It never causes another POST or a new job submission.
        let acknowledged:Bool
        do {_=try await send(route,body);acknowledged=true}
        catch {try Task.checkCancellation();acknowledged=false}
        guard let fresh=try? await latest() else{throw Failure.uncertain}
        switch action {
        case .offer(let target):
            guard fresh.generation==row.generation+1,fresh.device==target.id else {throw Failure.stale}
        case .repair(let scope):
            guard fresh.generation==row.generation else{throw Failure.stale}
            if !acknowledged && fresh.safeRepairs.contains(scope) {throw Failure.uncertain}
        }
        return fresh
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
    @State private var legacy=false
    @State private var targets=[JobRecovery.Target]()
    @State private var next:String?
    @State private var attention=true
    @State private var checked:Date?
    @State private var note:String?
    @State private var targetError=false
    @State private var loading=false
    @State private var sending:String?
    @State private var epoch=UUID()
    @State private var decision:Decision?
    private struct Decision:Identifiable {
        let row:JobRecovery.Record
        let action:JobRecovery.Action
        var id:String {row.id}
    }
    private var current:Bool {
        account.owner==owner && account.workspace===studio && studio.profile?.projectID==project
    }
    private var request:JobRecovery.Request {
        {path,body in
            guard current,phase == .active else{throw Issue.stale}
            let value=try await account.projectRequest(project,owner,path,body)
            guard current,phase == .active else{throw Issue.stale}
            return value
        }
    }
    private func message(_ error:Error)->String {
        switch error {
        case Issue.server(403):return "This device no longer has permission to recover jobs."
        case Issue.server(404):return "Job recovery is unavailable on this service version."
        case Issue.server(503):return "The service is temporarily unavailable. Pull down to refresh."
        default:return error.localizedDescription
        }
    }
    private func refresh(more:Bool=false) async {
        guard current,phase == .active,sending==nil,(!more || (next != nil && !loading)) else{return}
        let token=UUID()
        epoch=token
        loading=true
        note=nil
        let filter=attention
        defer {if epoch==token {loading=false}}
        do {
            let page=try await JobRecovery.read(project:project,attention:filter,cursor:more ? next:nil,send:request)
            try Task.checkCancellation()
            guard current,epoch==token,attention==filter else{return}
            var known=Set(page.jobs.map(\.id))
            let rows=more ? items.filter{known.insert($0.id).inserted}+page.jobs : page.jobs
            if !page.legacy && rows.contains(where:\.canOffer) {
                do {
                    let found=try await account.recoveryTargets(project,owner:owner)
                    try Task.checkCancellation()
                    guard current,epoch==token,attention==filter else{return}
                    targetError=false
                    targets=found
                } catch {
                    guard current,epoch==token,attention==filter,!Task.isCancelled else{return}
                    targetError=true
                    targets=[]
                }
            } else {targets=[];targetError=false}
            legacy=page.legacy
            items=rows
            checked=Date()
            next=page.next
        } catch {
            if !Task.isCancelled,current,epoch==token {note=message(error);checked=nil;targets=[]}
        }
    }
    private func apply(_ choice:Decision) async {
        guard current,sending==nil,!loading,checked != nil else{return}
        let token=epoch
        sending=choice.row.jobId
        note=nil
        defer {sending=nil}
        do {
            if case .offer(let target)=choice.action {
                let live=try await account.recoveryTargets(project,owner:owner)
                guard live.contains(target) else{throw JobRecovery.Failure.stale}
            }
            guard current,token==epoch else{throw Issue.stale}
            let result=try await JobRecovery.change(choice.row,to:choice.action,send:request)
            guard current,token==epoch else{return}
            items=items.map{$0.jobId==result.jobId ? result:$0}
            switch choice.action {
            case .offer(let target):note="Offer sent to "+target.label+". "+result.title+"."
            case .repair:note="Recovery scheduled. Pull down to check progress."
            }
        } catch {
            guard current,token==epoch else{return}
            note=message(error)
            checked=nil
            targets=[]
        }
    }
    @ViewBuilder private func cell(_ row:JobRecovery.Record)->some View {
        VStack(alignment:.leading,spacing:8){
            HStack {
                Text(row.name).font(.headline)
                Spacer()
                if sending==row.id {ProgressView()}
                else if let saved=row.saved {Text(Date(timeIntervalSince1970:Double(saved)),style:.relative).font(.caption).foregroundStyle(.secondary)}
            }
            Text(legacy ? row.status.capitalized : row.title).font(.subheadline.bold()).foregroundStyle(row.uncertain ? Color.orange:Color.primary)
            if !legacy && !row.guidance.isEmpty {Text(row.guidance).font(.subheadline)}
            if let device=row.device {
                let name=targets.first{$0.id==device}?.label ?? ("Desktop · "+String(device.prefix(6)).uppercased())
                Text(name).font(.caption).foregroundStyle(.secondary)
            }
            Text(row.jobId).font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
            if !legacy && row.canOffer {
                if targetError {
                    Text("Desktop availability could not be verified. Pull down to refresh.").font(.caption).foregroundStyle(.orange)
                } else if targets.isEmpty {
                    Text("Open a local executor for this project on a desktop, then refresh.").font(.caption).foregroundStyle(.secondary)
                } else {
                    Menu {
                        ForEach(targets) {target in
                            Button(target.label){decision=Decision(row:row,action:.offer(target))}
                        }
                    } label:{Label("Choose desktop",systemImage:"desktopcomputer")}
                }
            }
            ForEach(legacy ? [] : row.safeRepairs,id:\.self) {scope in
                Button(scope.label){decision=Decision(row:row,action:.repair(scope))}.buttonStyle(.borderless)
            }
        }.padding(.vertical,5).disabled(checked==nil || sending != nil || loading)
    }
    var body:some View {
        List {
            if current {
                Picker("Job filter",selection:$attention){
                    Text("Needs attention").tag(true)
                    Text("All jobs").tag(false)
                }.pickerStyle(.segmented).disabled(sending != nil)
                if legacy && checked != nil {
                    Label("This service provides job status only. Open Runs to manage desktop tasks. Moving or repairing cloud jobs requires a service update.", systemImage:"info.circle").font(.subheadline)
                }
                if let note {Text(note).font(.subheadline).textSelection(.enabled)}
                if let checked {Text("Checked "+checked.formatted(date:.omitted,time:.shortened)).font(.caption).foregroundStyle(.secondary)}
                if loading {ProgressView("Checking account jobs…")}
                if checked != nil && !loading && items.isEmpty && next==nil {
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
        .task(id:"\(current)-\(phase == .active)-\(attention)") {
            guard phase == .active,current else{return}
            if sending==nil {items=[];checked=nil;next=nil;targets=[]}
            await refresh()
        }
        .confirmationDialog("Confirm recovery",isPresented:Binding(get:{decision != nil},set:{if !$0 {decision=nil}}),
                            titleVisibility:.visible,presenting:decision) {choice in
            Button(choice.action.title){Task{await apply(choice)}}
            Button("Cancel",role:.cancel){}
        } message:{choice in
            switch choice.action {
            case .offer(let target):Text("Send this existing request to "+target.label+"? The desktop must accept before it starts. Check for local progress first.")
            case .repair:Text(choice.row.guidance)
            }
        }
    }
}
#endif
