import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

// Diagnostic context only. Each logical action gets an opaque random trace,
// each HTTP attempt a new parent span. Sampling is decided by the service.
struct CompanionTrace:Sendable {
    private let traceID:String
    init() {
        traceID=Self.word()+Self.word()
    }
    private static func word()->String {
        let hex=String(UInt64.random(in:1...UInt64.max),radix:16)
        return String(repeating:"0",count:16-hex.count)+hex
    }
    func attach(to request:inout URLRequest,accountAPI:String) {
        guard let url=request.url,url.scheme=="https",url.user==nil,url.password==nil,
              url.absoluteString.hasPrefix(accountAPI+"/"),
              request.value(forHTTPHeaderField:"Authorization")?.hasPrefix("Bearer ")==true,
              url.path=="/projects" || url.path.hasPrefix("/projects/") || url.path.hasPrefix("/v1/projects/") else{return}
        request.setValue("00-"+traceID+"-"+Self.word()+"-00",forHTTPHeaderField:"traceparent")
    }
}

// A session owns this small cache. Keys are used only for local equality,
// never as header values or log fields. Eviction never affects idempotency.
final class CompanionIntents:@unchecked Sendable {
    private struct Key:Hashable {
        let scope,target:String
        let id:UUID
    }
    private let lock=NSLock()
    private var entries=[(Key,CompanionTrace)]()
    func trace(_ id:String,scope:String,target:String="")->CompanionTrace {
        guard let uuid=UUID(uuidString:id) else{return CompanionTrace()}
        let key=Key(scope:scope,target:target,id:uuid)
        lock.lock()
        defer {lock.unlock()}
        if let previous=entries.last(where:{$0.0==key}) {return previous.1}
        let next=CompanionTrace()
        if entries.count==64 {entries.removeFirst()}
        entries.append((key,next))
        return next
    }
}

final class NoRedirect:NSObject,URLSessionTaskDelegate,@unchecked Sendable {
    func urlSession(_ session:URLSession, task:URLSessionTask, willPerformHTTPRedirection response:HTTPURLResponse,
                    newRequest request:URLRequest, completionHandler:@escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
    static let session = URLSession(configuration:.ephemeral,delegate:NoRedirect(),delegateQueue:nil)
}

#if !MAGS_TRACE_TEST
import CryptoKit

// A conflict explains why this exact mutation lost. It never authorizes a
// retry, identifies a person or counts as a receipt for the rejected request.
// Construct display copy locally, never from a server error or device name.
struct ActionConflict: LocalizedError {
    let project,desktop,rejected,operation:String
    let scope:String?
    let message:String
    var errorDescription:String? {message}

    private struct Winner:Decodable {
        let id,op,state:String
        let created:Int64?
        let revision:String?
    }
    private struct Envelope:Decodable {
        let v:Int
        let projectId,requestId:String
        let scope,feed,target,error:String?
        let revision:Int?
        let winner:Winner?
    }
    private static func uuid(_ id:String)->Bool {
        UUID(uuidString:id)?.uuidString.lowercased()==id
    }
    private static func envelope(_ data:Data,allowed:Set<String>) -> Envelope? {
        guard data.count<=4096,
              let raw=try? JSONSerialization.jsonObject(with:data) as? [String:Any],
              Set(raw.keys).isSubset(of:allowed.union(["v","error","projectId","requestId","winner"])),
              let reply=try? JSONDecoder().decode(Envelope.self,from:data),
              reply.v==1,
              uuid(reply.projectId),uuid(reply.requestId) else{return nil}
        if let w=reply.winner {
            guard uuid(w.id),w.id != reply.requestId,
                  let fields=raw["winner"] as? [String:Any],
                  Set(fields.keys).isSubset(of:["id","op","state","revision","created"]),
                  fields["revision"]==nil || w.revision != nil,
                  fields["created"]==nil || w.created != nil else{return nil}
        } else if raw["winner"] != nil {return nil}
        return reply
    }

    static func desktop(_ data:Data,profile:Profile,path:String,body:Data?) -> Self? {
        guard let project=profile.project,(try? Profile.accountProject(project))==profile,
              let reply=envelope(data,allowed:["scope","feed"]),reply.projectId==project,
              let scope=reply.scope,scope.isRef,let feed=reply.feed,uuid(feed),
              path=="desktop-requests/"+scope+"/"+feed,
              let body,let input=try? JSONDecoder().decode([String:String].self,from:body),
              input["id"]==reply.requestId,let op=input["op"],let w=reply.winner else{return nil}
        let name="Desktop "+feed.prefix(4).uppercased()
        let summary:String
        if op=="retry" {
            guard reply.error=="revision already requested",w.op=="retry",w.created==nil,
                  let hash=w.revision,hash.isDigest,hash==input["revision"] else{return nil}
            let status:String
            switch w.state {
            case "queued":status="already queued a retry"
            case "started":status="already started a retry"
            case "stale":status="marked the earlier retry as out of date"
            default:return nil
            }
            summary="\(name) \(status) for revision \(hash.prefix(12)). Refresh the workflow before deciding again."
        } else {
            let action=DesktopDevice.Receipt(id:w.id,op:w.op,state:w.state,created:w.created)
            guard reply.error=="a request is pending",w.state=="queued",action.valid,w.created != nil,
                  let session=input["session"],uuid(session),
                  DesktopDevice.Receipt(id:reply.requestId,op:op,state:"queued").valid,
                  w.op=="start" ? w.revision==nil : w.revision?.isDigest==true else{return nil}
            let revision=w.revision.map{" for revision \($0.prefix(12))"} ?? ""
            summary="\(name) already has “\(action.action)” queued\(revision). Refresh Recent requests before deciding again."
        }
        return Self(project:project,desktop:feed,rejected:reply.requestId,operation:op,scope:scope,message:summary)
    }

    static func studio(_ data:Data,path:String,body:[String:Any]?) -> Self? {
        let labels=["pause-auto":"Pause auto mode","resume-auto":"Resume auto mode",
                    "pause-workflow":"Pause workflow","resume-workflow":"Resume workflow"]
        guard let reply=envelope(data,allowed:["target","revision"]),
              path=="/projects/"+reply.projectId+"/studio",let target=reply.target,uuid(target),
              let body,body["target"] as? String==target,body["requestId"] as? String==reply.requestId,
              let op=body["op"] as? String,labels[op] != nil,
              let prior=body["revision"] as? Int,prior>=0,
              let revision=reply.revision,revision>=prior,revision<=9_007_199_254_740_991 else{return nil}
        let name="Desktop "+target.prefix(4).uppercased()
        let detail:String
        if let w=reply.winner {
            guard let label=labels[w.op],w.op.hasSuffix("-auto")==op.hasSuffix("-auto"),
                  w.created==nil,w.revision==nil,["waiting","started"].contains(w.state) else{return nil}
            detail=(w.state=="waiting" ? "queued":"started")+" “\(label)”"
        } else {
            guard revision>prior else{return nil}
            detail="changed"
        }
        return Self(project:reply.projectId,desktop:target,rejected:reply.requestId,operation:op,scope:nil,
                    message:"\(name) \(detail). Current revision \(revision). Refresh the desktop status before deciding again.")
    }
}

// Suppress repeated requests across the foreground monitors during a verified
// account-wide outage. Keep probing occasionally so a plan upgrade recovers.
private actor DailyLimit {
    static let shared=DailyLimit()
    private var until=[String:Date]()
    func check(_ origin:String) throws {
        let now=Date()
        if let end=until[origin],end>now,end.timeIntervalSince(now)<=60 { throw Issue.dailyLimit }
        until.removeValue(forKey:origin)
    }
    func record(_ origin:String) {
        let now=Date()
        let reset=Date(timeIntervalSince1970:(floor(now.timeIntervalSince1970/86400)+1)*86400)
        until[origin]=min(reset,now.addingTimeInterval(60))
    }
}
struct Transport {
    private struct CommandConflict: Decodable { let error: String }
    static func accountRequest(_ path:String,token:String,method:String,body:[String:Any]?,
                               trace:CompanionTrace) throws -> URLRequest {
        let origin=Profile.awsAccount.api
        guard let url=URL(string:origin+path) else{throw Issue.invalid}
        var req=URLRequest(url:url,cachePolicy:.reloadIgnoringLocalCacheData,timeoutInterval:20)
        req.setValue("Bearer "+token,forHTTPHeaderField:"Authorization")
        req.httpMethod=method
        if let body {
            req.setValue("application/json",forHTTPHeaderField:"Content-Type")
            req.httpBody=try JSONSerialization.data(withJSONObject:body)
        }
        trace.attach(to:&req,accountAPI:origin)
        return req
    }
    let profile:Profile
    let token:String
    var intents=CompanionIntents()
    #if COMPANION_TEST
    var signedPushEnvironment:String?="development"
    #else
    private var signedPushEnvironment:String? {
        Bundle.main.object(forInfoDictionaryKey:"MAGSAPNSEnvironment") as? String
    }
    #endif
    #if DEBUG && targetEnvironment(simulator) && MAGS_MERGE_FIXTURE
    var send:(URLRequest) async throws -> (Data,URLResponse) = { _ in throw Issue.account }
    #else
    var send:(URLRequest) async throws -> (Data,URLResponse) = { try await NoRedirect.session.data(for:$0) }
    #endif
    private func request(_ path:String, body:Data? = nil, method:String = "GET", binary:Bool = false,isDecision:Bool = false,
                         trace:CompanionTrace=CompanionTrace(),authorize:(@MainActor () -> Bool)? = nil) async throws -> Data {
        _ = try profile.checked()
        guard !token.isEmpty, let url=URL(string:profile.api+"/v1/projects/"+profile.projectID+"/"+path) else { throw Issue.invalid }
        var req=URLRequest(url:url, cachePolicy:.reloadIgnoringLocalCacheData, timeoutInterval:30)
        req.httpMethod=method
        req.setValue("Bearer "+token,forHTTPHeaderField:"Authorization")
        trace.attach(to:&req,accountAPI:Profile.awsAccount.api)
        if let body {
            req.httpBody=body
            req.setValue(binary ? "application/octet-stream" : "application/json",forHTTPHeaderField:"Content-Type")
            req.setValue(String(body.count),forHTTPHeaderField:"Content-Length")
        }
        // A late success from a suspended upload must not start the next
        // request (especially a checkpoint or command) in a cancelled task.
        try Task.checkCancellation()
        try await DailyLimit.shared.check(profile.api)
        try Task.checkCancellation()
        // Validate a still-live recovery review only after the last suspension
        // and all local request checks. Do not reserve a ticket on quota denial.
        if let authorize, !(await authorize()) { throw Issue.stale }
        let (data,response)=try await send(req)
        guard let res=response as? HTTPURLResponse, res.url==url else { throw Issue.invalid }
        if res.statusCode==429, url.host?.hasSuffix(".workers.dev")==true,
           res.mimeType=="text/html",data.count<=65536,
           let page=String(data:data,encoding:.utf8),page.range(of:#"\bError\s*(?:<[^>]+>\s*){0,4}1027\b"#,options:[.regularExpression,.caseInsensitive]) != nil {
            await DailyLimit.shared.record(profile.api)
            throw Issue.dailyLimit
        }
        if res.statusCode==409 {
            if method=="POST",let problem=ActionConflict.desktop(data,profile:profile,path:path,body:body) {
                throw problem
            }
            // The Worker replays an exact command receipt before validating
            // revisions. Only its explicit stale-job rejection can be parked.
            // A generic 409 may be a command-ID or checkpoint conflict.
            if isDecision, data.count<=4096,
               let problem=try? JSONDecoder().decode(CommandConflict.self,from:data),
               problem.error=="refresh before changing a stale job" {
                throw Issue.staleDecision
            }
            throw Issue.conflict
        }
        if [401,403].contains(res.statusCode) { throw Issue.account }
        guard (200..<300).contains(res.statusCode) else { throw Issue.server(res.statusCode) }
        guard data.count<=8388608 else { throw Issue.oversized }
        return data
    }
    func notificationSettings(scope:String,device:String,op:String,token:String?=nil,
                              reviews:Bool=true,failures:Bool=true,completions:Bool=true,sound:Bool=true,activity:Bool=true) async throws -> String {
        try await notificationReceipt(scope:scope,device:device,op:op,token:token,reviews:reviews,failures:failures,
                                      completions:completions,sound:sound,activity:activity,routeNonce:nil).state
    }
    func notificationRegistration(scope:String,device:String,token:String,routeNonce:String,
                                  reviews:Bool=true,failures:Bool=true,completions:Bool=true,sound:Bool=true,activity:Bool=true) async throws -> String? {
        guard UUID(uuidString:routeNonce)?.uuidString.lowercased()==routeNonce else { throw Issue.invalid }
        let receipt=try await notificationReceipt(scope:scope,device:device,op:"register",token:token,reviews:reviews,failures:failures,
                                                  completions:completions,sound:sound,activity:activity,routeNonce:routeNonce)
        guard receipt.state=="on" else{throw Issue.invalid}
        return receipt.route
    }
    func disableNotificationEnrollment(scope:String,device:String,routeNonce:String) async throws {
        guard UUID(uuidString:routeNonce)?.uuidString.lowercased()==routeNonce else{throw Issue.invalid}
        let receipt=try await notificationReceipt(scope:scope,device:device,op:"disable-enrollment-v1",
            token:nil,reviews:false,failures:false,completions:false,sound:false,activity:false,routeNonce:routeNonce)
        guard ["off","replaced"].contains(receipt.state) else{throw Issue.invalid}
    }
    private func notificationReceipt(scope:String,device:String,op:String,token:String?,reviews:Bool,failures:Bool,
                                     completions:Bool,sound:Bool,activity:Bool,routeNonce:String?) async throws -> (state:String,route:String?) {
        // The push token can only be sent to the pinned account project or
        // the original staging service, never an arbitrary pairing profile.
        let accountProject=profile.project.flatMap { try? Profile.accountProject($0) }
        guard scope.isRef, UUID(uuidString:device) != nil, ["register","disable","test","status","disable-enrollment-v1"].contains(op),
              accountProject==profile || profile.api == "https://mags-private-staging.2521andy.workers.dev" else { throw Issue.invalid }
        let environment:String
        switch signedPushEnvironment {
        case "development":environment="sandbox"
        case "production" where accountProject==profile:environment="production"
        default:throw Issue.invalid
        }
        // A legacy server ignores new fields. A distinct operation keeps
        // production requests from touching an old sandbox installation.
        let operation=environment=="production" ? op+"-production":op
        var fields:[String:Any]=["op":operation,"device":device]
        if accountProject==profile {fields["environment"]=environment}
        if op=="disable-enrollment-v1" {
            guard accountProject==profile,let routeNonce else{throw Issue.invalid}
            fields["routeNonce"]=routeNonce
        }
        if op=="register" {
            guard let token,token.matches(#"([a-f0-9]{2}){16,128}"#) else { throw Issue.invalid }
            if let routeNonce {
                guard accountProject==profile else {throw Issue.invalid}
                fields["routeNonce"]=routeNonce
            }
            fields["token"]=token
            fields["reviews"]=reviews
            fields["failures"]=failures
            fields["completions"]=completions
            fields["sound"]=sound
            fields["activity"]=activity
        }
        let reply=try await request("notifications/"+scope,body:try JSONSerialization.data(withJSONObject:fields),method:"POST")
        guard let receipt=try JSONSerialization.jsonObject(with:reply) as? [String:String],
              let state=receipt["state"],receipt["environment"]==environment ||
              (environment=="sandbox" && receipt["environment"]==nil) else {throw Issue.invalid}
        if op=="disable-enrollment-v1" {
            guard let routeNonce,receipt["cancelledNonce"]==routeNonce,receipt["environment"]==environment else{throw Issue.invalid}
        }
        if receipt["routeNonce"] != nil || receipt["alertRoute"] != nil {
            guard let routeNonce,receipt["routeNonce"]==routeNonce,receipt["environment"]==environment,
                  let route=receipt["alertRoute"],route.isDigest else{throw Issue.invalid}
            return (state,route)
        }
        // A legacy server can still deliver generic alerts. It cannot
        // establish authority to open a specific screen from the payload.
        return (state,nil)
    }
    func events(after:Int64) async throws -> [Event] {
        let data=try await request("events?after=\(after)")
        return try JSONDecoder().decode([Event].self,from:data)
    }
    func previousTask(_ job:Job,in workspace:Workspace) async throws -> PreviousTask {
        guard job.mayCopy,job.projectScope==nil || job.projectScope==workspace.scope else {throw Issue.stale}
        let raw=try await object(job.commit,job.input)
        let source=try JobTarget.verified(raw,for:job)
        guard source.scope==workspace.scope,source.revision<=workspace.head.revision else {throw Issue.stale}
        let original:Manifest
        if source.digest==workspace.head.digest {original=workspace.manifest}
        else {original=try JSONDecoder().decode(Manifest.self,from:try await object(source.scope,source.digest))}
        return try PreviousTask(job:job,raw:raw,original:original,space:workspace)
    }
    func object(_ scope:String,_ hash:String) async throws -> Data {
        guard scope.isRef,hash.isDigest else { throw Issue.invalid }
        let data=try await request("objects/"+scope+"/"+hash)
        guard data.count<=4194304,data.digest==hash else { throw Issue.invalid }
        return data
    }
    private func upload(_ data:Data,to scope:String,trace:CompanionTrace=CompanionTrace()) async throws {
        guard scope.isRef,!data.isEmpty,data.count<=4194304 else { throw Issue.oversized }
        let receipt=try await request("objects/"+scope+"/"+data.digest,body:data,method:"PUT",binary:true,trace:trace)
        struct Receipt:Decodable { let digest:String }
        guard try JSONDecoder().decode(Receipt.self,from:receipt).digest==data.digest else { throw Issue.invalid }
    }
    func deliver(_ draft:Draft) async throws {
        guard profile.permits(draft) else { throw Issue.disabledPreview }
        let command=draft.command
        let trace=intents.trace(command.id,scope:profile.projectID)
        if let bytes=draft.payload {
            guard let commit=command.commit,command.input==bytes.digest else { throw Issue.invalid }
            try await upload(bytes,to:commit,trace:trace)
        }
        let isDecision=command.revision != nil && (command.type=="approve" || command.type=="cancel")
        let data=try await request("commands",body:JSONEncoder().encode(command),method:"POST",isDecision:isDecision,trace:trace)
        let event=try JSONDecoder().decode(Event.self,from:data)
        guard event.job.id==command.job,event.type==command.type,event.seq>0,event.job.valid else { throw Issue.invalid }
    }
    private func pointer(_ scope:String) async throws -> Pointer {
        guard scope.isRef else { throw Issue.invalid }
        return try JSONDecoder().decode(Pointer.self,from:try await request("files/"+scope))
    }
    func workspace(named name:String,previous:Workspace?=nil) async throws -> Workspace {
        let scope=try Workspace.scope(for:name)
        let head=try await pointer(scope)
        // Reuse only a verified manifest from this workspace and this exact revision.
        if let previous,previous.scope==scope {
            if previous.head==head { return previous }
            guard head.revision>previous.head.revision else { throw Issue.invalid }
        }
        if head.revision==0 && head.digest.isEmpty {
            return Workspace(scope:scope,head:head,manifest:Manifest(v:1,revision:0,parent:"",files:[]))
        }
        let raw=try await object(scope,head.digest)
        let doc=try JSONDecoder().decode(Manifest.self,from:raw)
        guard doc.v==1,doc.revision==head.revision,doc.revision>0,doc.files.count<=24000,
              Set(doc.files.map { $0.path.lowercased() }).count==doc.files.count else { throw Issue.invalid }
        return Workspace(scope:scope,head:head,manifest:doc)
    }
    func contents(_ entry:Entry,in space:Workspace) async throws -> Data {
        guard let blob=entry.blob,blob.size<=16777216 else { throw Issue.oversized }
        var bytes=Data()
        for part in blob.parts { bytes.append(try await object(space.scope,part)) }
        guard bytes.count==blob.size,bytes.digest==blob.h else { throw Issue.invalid }
        return bytes
    }
    func saveNote(_ text:String,entry:Entry,in space:Workspace) async throws -> Workspace {
        let data=Data(text.utf8)
        guard entry.editable,entry.blob != nil,data.count<=262144,
              let i=space.manifest.files.firstIndex(of:entry),space.head.revision<Int.max else { throw Issue.invalid }
        try WorkspaceNote.validate(text)
        if !data.isEmpty { try await upload(data,to:space.scope) }
        var doc=Manifest(v:1,revision:space.head.revision+1,parent:space.head.digest,files:space.manifest.files)
        doc.files[i].blob=Entry.Blob(h:data.digest,size:data.count,parts:data.isEmpty ? [] : [data.digest])
        return try await publish(doc,in:space)
    }
    func addLayout(_ bytes:Data,in space:Workspace) async throws -> Workspace {
        guard space.head.revision<Int.max,space.manifest.files.count<24000,bytes.count<=2097152,
              let object=try JSONSerialization.jsonObject(with:bytes) as? [String:Any],
              let kind=object["kind"] as? String,["bsp","cave","wfc","graybox"].contains(kind),
              let checks=object["validation"] as? [String:Any],checks["ok"] as? Bool==true else { throw Issue.invalid }
        let path="Assets/_Project/Levels/"+kind+"-"+bytes.digest.prefix(16)+".level.json"
        return try await insert(path,bytes,in:space)
    }
    // Only the disposable challenge workspace may be changed by this check.
    func phoneCheck(code:String) async throws {
        guard code.matches("[a-f0-9]{16}") else { throw Issue.invalid }
        let name="check-"+code
        let deadline=ContinuousClock.now.advanced(by:.seconds(75))
        var previous:Workspace?
        while ContinuousClock.now<deadline {
            try Task.checkCancellation()
            let next=try await workspace(named:name,previous:previous)
            guard next.manifest.files.count==1,let file=next.visible.first,file.path=="Docs/Pairing.md",
                  let blob=file.blob,blob.size<=32,(1...4).contains(next.head.revision) else { throw Issue.invalid }
            let step=next.head.revision
            let expected=["Desktop","Phone","Received","Done"][step-1]
            let data=try await contents(file,in:next)
            guard let text=String(data:data,encoding:.utf8),text.matches(expected+" [a-f0-9]{16}") else { throw Issue.invalid }
            if step==4 { return }
            previous=next
            if step==2 {
                try await Task.sleep(for:.seconds(2))
            } else {
                let reply=(step==1 ? "Phone " : "Done ")+text.suffix(16)
                previous=try await saveNote(reply,entry:file,in:next)
                if step==3 { return }
            }
        }
        throw URLError(.timedOut)
    }
    func repository(scope:String,query:[String:Any]) async throws -> [String:Any] {
        guard scope.isRef else { throw Issue.invalid }
        let route="repository/"+scope
        let bytes:Data
        if query["action"] as? String=="info" { bytes=try await request(route) }
        else { bytes=try await request(route,body:JSONSerialization.data(withJSONObject:query),method:"POST") }
        guard let result=try JSONSerialization.jsonObject(with:bytes) as? [String:Any] else { throw Issue.invalid }
        return result
    }
    func toolDirectory() async throws -> Data {
        let data = try await request("tool-directory")
        guard let rows = try JSONSerialization.jsonObject(with: data) as? [[String: Any]],
              rows.count <= 1000, rows.allSatisfy({ ($0["role"] as? String)?.isLabel == true &&
                  ($0["tool"] as? String)?.isLabel == true && $0["schema"] is [String: Any] &&
                  $0["available"] is Bool }) else { throw Issue.invalid }
        return data
    }
    func catalog() async throws -> [ProjectTool] {
        let items=try JSONDecoder().decode([ProjectTool].self,from:try await request("catalog"))
        guard items.count<=1000,Set(items).count==items.count,items.allSatisfy({$0.role.isLabel && $0.tool.isLabel}) else { throw Issue.invalid }
        return items
    }
    func checkConnection(_ name:String,previous:Workspace?=nil,create:Bool=false) async throws -> Workspace {
        _ = try Workspace.scope(for:name)
        let page=try await events(after:0)
        _ = try Snapshot().applying(page)
        let latest=try await workspace(named:name,previous:previous)
        if create {
            guard latest.head.revision==0 else { throw Issue.conflict }
            return try await insert("Docs/Project.md",Data(("# "+name+"\n").utf8),in:latest)
        }
        guard latest.head.revision>0 else { throw Issue.noCheckpoint }
        return latest
    }
    func generate(_ kind:CloudAsset,value:Int) async throws -> Data {
        guard (1...360).contains(value) else { throw Issue.invalid }
        let body=try JSONSerialization.data(withJSONObject:["kind":kind.rawValue,"value":value])
        let data=try await request("generate",body:body,method:"POST")
        _ = try kind.path(data)
        return data
    }
    func addAsset(_ kind:CloudAsset,data:Data,in space:Workspace) async throws -> Workspace {
        try await insert(kind.path(data),data,in:space)
    }
    func addBlock(_ bytes:Data,job:Job,in space:Workspace) async throws -> Workspace {
        guard job.valid,job.state=="done",job.plan.first=="mesh.block",job.outputs.last==bytes.digest,
              (65...4194304).contains(bytes.count),bytes.starts(with:Data("Kaydara FBX Binary  ".utf8)+Data([0,26,0])) else { throw Issue.invalid }
        return try await insert("Art/Block-"+bytes.digest.prefix(16)+".fbx",bytes,in:space)
    }
    private func insert(_ path:String,_ bytes:Data,in space:Workspace) async throws -> Workspace {
        guard space.head.revision<Int.max,!bytes.isEmpty,bytes.count<=4194304 else { throw Issue.invalid }
        if let existing=space.manifest.files.first(where:{$0.path.lowercased()==path.lowercased()}) {
            guard existing.path==path && existing.blob?.h==bytes.digest else { throw Issue.conflict }
            // After a lost receipt the manifest can outlive a missing or
            // damaged object. Confirm the bytes before reporting success.
            guard existing.blob?.size==bytes.count,
                  try await contents(existing,in:space)==bytes else { throw Issue.invalid }
            return space
        }
        guard space.manifest.files.count<24000 else { throw Issue.invalid }
        try await upload(bytes,to:space.scope)
        var doc=Manifest(v:1,revision:space.head.revision+1,parent:space.head.digest,files:space.manifest.files)
        doc.files.append(Entry(path:path,blob:.init(h:bytes.digest,size:bytes.count,parts:[bytes.digest])))
        doc.files.sort { $0.path.utf8.lexicographicallyPrecedes($1.path.utf8) }
        return try await publish(doc,in:space)
    }
    // Publish all selected inputs in one conditional manifest update, even for multi-file models.
    func addToolInputs(_ inputs:[String:URL],in space:Workspace) async throws -> Workspace {
        guard !inputs.isEmpty,space.head.revision>0,space.head.revision<Int.max else {throw Issue.invalid}
        var entries=space.manifest.files
        let existing=Dictionary(uniqueKeysWithValues:entries.map{($0.path.lowercased(),$0)})
        guard Set(inputs.keys.map{$0.lowercased()}).count==inputs.count else {throw Issue.conflict}
        for path in inputs.keys.sorted() {
            guard path.matches(#"(?:_Staging/cloud/inputs|Assets/_Project/Imports)/[a-f0-9-]{36}/[\p{L}\p{N}_][\p{L}\p{N}_. -]{0,180}\.[a-zA-Z0-9]{1,20}"#),
                  let url=inputs[path],url.isFileURL else {throw Issue.invalid}
            let file=try FileHandle(forReadingFrom:url)
            defer {try? file.close()}
            var hash=SHA256(),parts:[String]=[],size=0
            while let block=try file.read(upToCount:4194304),!block.isEmpty {
                try Task.checkCancellation()
                size+=block.count
                guard size<=268435456 else {throw Issue.oversized}
                hash.update(data:block)
                try await upload(block,to:space.scope)
                parts.append(block.digest)
            }
            guard size>0,parts.count==(size+4194303)/4194304 else {throw Issue.invalid}
            let digest=hash.finalize().map{String(format:"%02x",$0)}.joined()
            let entry=Entry(path:path,blob:.init(h:digest,size:size,parts:parts))
            if let old=existing[path.lowercased()] {
                guard old==entry else {throw Issue.conflict}
            } else {entries.append(entry)}
        }
        guard entries.count<=24000 else {throw Issue.oversized}
        if entries.count==space.manifest.files.count {return space}
        entries.sort{$0.path.utf8.lexicographicallyPrecedes($1.path.utf8)}
        return try await publish(Manifest(v:1,revision:space.head.revision+1,parent:space.head.digest,files:entries),in:space)
    }
    private func publish(_ doc:Manifest,in space:Workspace) async throws -> Workspace {
        let encoder=JSONEncoder()
        encoder.outputFormatting=[.sortedKeys,.withoutEscapingSlashes]
        let raw=try encoder.encode(doc)
        try await upload(raw,to:space.scope)
        let change=try JSONSerialization.data(withJSONObject:["expected":space.head.revision,"parent":space.head.digest,"digest":raw.digest])
        let expected=Pointer(revision:doc.revision,digest:raw.digest)
        let response:Data
        do {
            response=try await request("files/"+space.scope,body:change,method:"PUT")
        } catch {
            // A committed checkpoint can outlive its reply. Confirm exactly the intended
            // revision and digest without writing again or rebasing over a desktop edit.
            try Task.checkCancellation()
            if case Issue.account=error { throw error }
            guard let current=try? await pointer(space.scope),current==expected else { throw error }
            return Workspace(scope:space.scope,head:expected,manifest:doc)
        }
        guard try JSONDecoder().decode(Pointer.self,from:response)==expected else { throw Issue.invalid }
        return Workspace(scope:space.scope,head:expected,manifest:doc)
    }
}

extension Transport {
    func saveBacklog(_ next: SharedBacklog, in space: Workspace) async throws -> Workspace {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        let data = try encoder.encode(next.checked())
        guard data.count <= 4194304 else { throw Issue.oversized }
        guard let i = space.manifest.files.firstIndex(where: { $0.path == SharedBacklog.path }) else {
            return try await insert(SharedBacklog.path, data, in: space)
        }
        guard space.head.revision < Int.max else { throw Issue.invalid }
        if space.manifest.files[i].blob?.h == data.digest { return space }
        try await upload(data, to: space.scope)
        var doc = Manifest(v:1,revision:space.head.revision+1,parent:space.head.digest,files:space.manifest.files)
        doc.files[i].blob = Entry.Blob(h:data.digest,size:data.count,parts:[data.digest])
        return try await publish(doc,in:space)
    }
}

extension Transport {
    func sharedBacklog(in space: Workspace) async throws -> SharedBacklog {
        guard let entry = space.visible.first(where: { $0.path == SharedBacklog.path }) else { return SharedBacklog() }
        return try JSONDecoder().decode(SharedBacklog.self, from: await contents(entry, in: space)).checked()
    }
    func retryDesktop(_ run: DesktopActivity.Run, feed:String, in space:Workspace) async throws -> String {
        guard space.scope.isRef,run.canRetry, let revision=run.revision, UUID(uuidString:feed)?.uuidString.lowercased()==feed,
              run.id.isLabel || run.id.matches("[A-Za-z0-9_-]{1,128}") else { throw Issue.stale }
        let id=UUID().uuidString.lowercased()
        let payload=["op":"retry","id":id,"idea":run.id,"revision":revision]
        let trace=intents.trace(id,scope:space.scope,target:feed)
        let bytes=try await request("desktop-requests/"+space.scope+"/"+feed,body:try JSONEncoder().encode(payload),method:"POST",trace:trace)
        struct Reply:Decodable {let id,state:String;let op:String?}
        let response=try JSONDecoder().decode(Reply.self,from:bytes)
        let state=response.state
        guard response.id==payload["id"],response.op==nil || response.op=="retry",
              ["queued","started","stale"].contains(state) else { throw Issue.invalid }
        if state=="stale" { throw Issue.stale }
        return state
    }
    func desktopActivity(in space: Workspace) async throws -> [DesktopActivity] {
        var records=[DesktopActivity]()
        for entry in space.visible {
            guard let id=DesktopActivity.feedID(from:entry.path) else { continue }
            let bytes=try await contents(entry,in:space)
            let feed=try JSONDecoder().decode(DesktopActivity.self,from:bytes)
            guard feed.v==1,feed.feed==id,feed.items.count<=1000,
                  Set(feed.items.map(\.id)).count==feed.items.count else { throw Issue.invalid }
            records.append(feed)
        }
        return records.sorted { $0.id < $1.id }
    }
    func removeWorkflow(_ flow:WorkspaceWorkflow,in space:Workspace) async throws ->Workspace {
        guard let path=flow.historyMarker,let current=try await workflows(in:space).first(where:{$0.id==flow.id}),
              current.entry==flow.entry,current.historyMarker==path else {throw Issue.stale}
        return try await insert(path,Data("removed\n".utf8),in:space)
    }
    func workflows(in space: Workspace) async throws -> [WorkspaceWorkflow] {
        var found: [String:WorkspaceWorkflow] = [:]
        for entry in space.visible {
            guard let report = WorkflowRecord.job(from: entry.path) else { continue }
            try Task.checkCancellation()
            let data = try await contents(entry, in: space)
            let value = try JSONDecoder().decode(WorkflowRecord.self, from: data)
            guard value.blueprintDigest.isDigest, value.source.map(WorkflowRecord.isJob) ?? true else { throw Issue.invalid }
            let item = WorkspaceWorkflow(report: report, entry: entry, value: value)
            if let previous = found[item.id] {
                let a = previous.value.sequence ?? 0, b = value.sequence ?? 0
                guard a != b else { throw Issue.conflict }
                if a > b { continue }
            }
            found[item.id] = item
        }
        let hidden=Set(space.visible.filter { $0.path.hasPrefix("Docs/Studio/Removed/") && $0.blob?.h==Data("removed\n".utf8).digest }.map(\.path))
        return found.values.filter { !hidden.contains($0.historyMarker ?? "") }.sorted {
            if ($0.value.gate == "awaiting-approval") != ($1.value.gate == "awaiting-approval") { return $0.value.gate == "awaiting-approval" }
            return ($0.value.blueprint.title, $0.id) < ($1.value.blueprint.title, $1.id)
        }
    }
}

extension Transport {
    func desktops(in space:Workspace) async throws -> [DesktopDevice] {
        struct ListReply: Decodable { let devices:[DesktopDevice]; let next:String? }
        guard space.scope.isRef else { throw Issue.invalid }
        var all=[DesktopDevice](),cursor=""
        repeat {
        try Task.checkCancellation()
        var query=["op":"devices","afterFeed":cursor,"messageVersion":"v1","pauseVersion":"v1","assetReviews":"v1","mergeReviews":"v1",
            "repairs":"v1","repairChoices":"v1","handoff":"v1","phone":CompanionIdentity.installation]
        if profile.api==Profile.awsAccount.api {query["phoneIntake"]="v1"}
        let body=try JSONEncoder().encode(query)
        let data=try await request("desktop-requests/"+space.scope+"/00000000-0000-0000-0000-000000000000",body:body,method:"POST")
        let page=try JSONDecoder().decode(ListReply.self,from:data)
        let rows=page.devices
        guard rows.count<=32, Set(rows.map(\.feed)).count==rows.count,
              rows.allSatisfy({ d in UUID(uuidString:d.feed)?.uuidString.lowercased()==d.feed &&
                  (d.pickups ?? []).allSatisfy(\.valid) && !d.label.isEmpty && d.label.count<=80 && d.age>=0 && d.validHistory &&
                  // Keep otherwise valid presence rows so a broken identity cannot
                  // hide other devices. Action checks still require supportsReview.
                  (d.repairs==nil || (d.online && d.reviewVersion==2 && (d.repairs?.count ?? 0)<=24 && d.repairs?.allSatisfy({$0.valid})==true && Set((d.repairs ?? []).map{$0.id}).count==d.repairs?.count)) &&
                  (d.merges==nil || (d.online && d.reviewVersion==2 && d.merges?.valid==true)) &&
                  (d.assets==nil || (d.online && d.reviewVersion==2 && d.assets?.valid==true)) &&
                  (d.tool==nil || (d.online && d.reviewVersion==2 && d.tool?.valid==true)) &&
                  (!d.online || (d.age<=75 && d.session.flatMap { UUID(uuidString:$0) } != nil)) })
        else { throw Issue.invalid }
        all.append(contentsOf:rows)
        guard let next=page.next else {break}
        guard next>cursor,rows.last?.feed==next else{throw Issue.invalid}
        cursor=next
        } while true
        guard Set(all.map(\.feed)).count==all.count else{throw Issue.invalid}
        return all.sorted{a,b in a.connected != b.connected ? a.connected : a.age<b.age}
    }

    // Status never enters the mutation route. An unsupported status API,
    // a mismatched receipt or a generic 409 is not proof of absence.
    func workflowStatus(_ intent:DesktopControlIntent,route:DesktopControlIntent.Route) async throws -> DesktopControlIntent.Lookup {
        guard intent.valid,intent.route==route,profile.projectID==route.project,let id=intent.body["id"] else{throw Issue.stale}
        let path="desktop-requests/"+route.scope+"/"+route.feed
        let bytes=try JSONSerialization.data(withJSONObject:["op":"run-status","request":intent.body])
        let trace=intents.trace(id,scope:route.scope,target:route.feed)
        let data=try await request(path,body:bytes,method:"POST",trace:trace)
        return try intent.check(data,allowAbsent:true)
    }
    func controlWorkflow(_ intent:DesktopControlIntent,route:DesktopControlIntent.Route,run:DesktopActivity.Run,
                         task:String?,device:DesktopDevice) async throws -> DesktopDevice.Receipt {
        guard intent.route==route,profile.projectID==route.project,intent.canSend(device,run:run,task:task),
              let id=intent.body["id"] else{throw Issue.stale}
        let trace=intents.trace(id,scope:route.scope,target:route.feed)
        let data=try await request("desktop-requests/"+route.scope+"/"+route.feed,body:JSONEncoder().encode(intent.body),method:"POST",trace:trace)
        guard case .found(let receipt)=try intent.check(data,allowAbsent:false) else{throw Issue.invalid}
        return receipt
    }

    func preparePhoneWorkflow(_ brief:PhoneWorkflowBrief) async throws ->PhoneWorkflowBrief.Prepared {
        guard brief.valid,profile.api==Profile.awsAccount.api,profile.projectID==brief.route.project
            else{throw Issue.stale}
        let route=brief.route
        let trace=intents.trace(brief.intent,scope:route.scope,target:route.feed)
        let data=try await request("desktop-requests/"+route.scope+"/"+route.feed,
            body:JSONEncoder().encode(brief.prepareBody),method:"POST",trace:trace)
        return try PhoneWorkflowBrief.Prepared.verify(data,brief:brief)
    }

    func confirmPhoneWorkflow(_ brief:PhoneWorkflowBrief,prepared:PhoneWorkflowBrief.Prepared) async throws ->PhoneWorkflowBrief.Confirmed {
        guard brief.valid,profile.api==Profile.awsAccount.api,profile.projectID==brief.route.project
            else{throw Issue.stale}
        let route=brief.route
        let trace=intents.trace(brief.intent,scope:route.scope,target:route.feed)
        let body=try JSONSerialization.data(withJSONObject:prepared.confirmBody(brief))
        let data=try await request("desktop-requests/"+route.scope+"/"+route.feed,body:body,method:"POST",trace:trace)
        return try PhoneWorkflowBrief.Confirmed.verify(data,prepared:prepared)
    }

    func phoneWorkflowStatus(_ brief:PhoneWorkflowBrief) async throws ->PhoneWorkflowBrief.Status {
        guard brief.valid,profile.api==Profile.awsAccount.api,profile.projectID==brief.route.project
            else{throw Issue.stale}
        let route=brief.route
        let trace=intents.trace(brief.intent,scope:route.scope,target:route.feed)
        let data=try await request("desktop-requests/"+route.scope+"/"+route.feed,
            body:JSONEncoder().encode(brief.statusBody),method:"POST",trace:trace)
        return try PhoneWorkflowBrief.Status.verify(data,brief:brief)
    }

    func reviewComments(scope:String,feed:String,revision:String,change:String,adding:String?=nil,id:UUID?=nil) async throws -> [ChangeComment] {
        guard scope.isRef,UUID(uuidString:feed) != nil,revision.isDigest,change.isDigest else {throw Issue.invalid}
        var payload=["op":id==nil ? "comment-list":adding==nil ? "comment-delete":"comment-add","revision":revision,"change":change]
        payload["id"]=id?.uuidString.lowercased()
        if let adding {
            guard id != nil,!adding.isEmpty,adding.utf8.count<=2000,!adding.contains("\0") else{throw Issue.invalid}
            payload["body"]=adding
        }
        let data=try await request("desktop-requests/"+scope+"/"+feed,body:JSONEncoder().encode(payload),method:"POST")
        struct Page:Decodable {let comments:[ChangeComment]}
        let rows=try JSONDecoder().decode(Page.self,from:data).comments
        guard rows.count<=40,Set(rows.map(\.id)).count==rows.count,
              rows.allSatisfy({$0.body.utf8.count<=2000 && $0.created>0 && !$0.body.contains("\0")}) else{throw Issue.invalid}
        return rows
    }

    func messageTask(id:UUID,text:String,task:String,run:DesktopActivity.Run,device:DesktopDevice,in space:Workspace) async throws -> DesktopDevice.Receipt {
        let body=text.trimmingCharacters(in:.whitespacesAndNewlines)
        guard space.scope.isRef,device.ready,device.messageVersion==1,let session=device.session,
              UUID(uuidString:session) != nil,UUID(uuidString:device.feed) != nil,
              run.id.matches("[a-zA-Z0-9_-]{1,128}"),task.matches("[a-zA-Z0-9_-]{1,128}"),
              run.gate=="approved",run.manualPause != true,let digest=run.controlRevision,digest.isDigest,
              run.tasks.contains(where:{$0.id==task && $0.status=="running" && $0.manualPause != true}),
              !body.isEmpty,!body.contains("\0"),body.utf8.count<=4000 else {throw Issue.stale}
        let payload=["op":"message-task","id":id.uuidString.lowercased(),"session":session,"idea":run.id,
                     "digest":digest,"task":task,"prompt":body]
        let data=try await request("desktop-requests/"+space.scope+"/"+device.feed,body:JSONEncoder().encode(payload),method:"POST")
        let receipt=try JSONDecoder().decode(DesktopDevice.Receipt.self,from:data)
        guard receipt.valid,receipt.id==payload["id"],receipt.op=="message-task" else {throw Issue.invalid}
        return receipt
    }

    func runOnDesktop(_ device: DesktopDevice,in space:Workspace,id:UUID,prompt:String?=nil,source:Job?=nil,
                      approve:DesktopActivity.Run?=nil,decision:DesktopDecision = .approve,
                      feedback:String="",tool:DesktopDevice.ToolPrompt?=nil,asset:MacAsset?=nil,merge:MacMerge?=nil,reviewed:Data?=nil,
                      authorize:(@MainActor () -> Bool)? = nil) async throws -> DesktopDevice.Receipt {
        guard space.scope.isRef,device.ready,let session=device.session,UUID(uuidString:session) != nil,
              UUID(uuidString:device.feed)?.uuidString.lowercased()==device.feed else { throw Issue.stale }
        var payload=["session":session,"id":id.uuidString.lowercased()]
        if let source {
            guard source.mayTransfer,source.projectScope==space.scope,device.desktopFirst==true,prompt != nil,
                  approve==nil,tool==nil,asset==nil,merge==nil else {throw Issue.stale}
            payload["source"]=source.id
        }
        if let merge {
            guard decision == .merge,device.supportsReview,device.merges?.valid==true,device.merges?.items.contains(merge)==true,
                  tool==nil,asset==nil,approve==nil,prompt==nil,feedback.isEmpty,let reviewed else{throw Issue.stale}
            _=try merge.verified(reviewed)
            payload["op"]=decision.rawValue
            payload["idea"]=merge.id
            payload["digest"]=merge.digest
        } else if reviewed != nil || decision == .merge {throw Issue.invalid}
        else if let asset {
            guard device.supportsReview,asset.detail != nil,device.assets?.items.contains(asset)==true,tool==nil,approve==nil,prompt==nil,
                  [.importAsset,.reviseAsset,.rejectAsset].contains(decision) else {throw Issue.stale}
            if decision != .importAsset {
                let note=feedback.trimmingCharacters(in:.whitespacesAndNewlines)
                guard !note.isEmpty,note.utf8.count<=4000,!note.contains("\0") else {throw Issue.invalid}
                payload["prompt"]=note
            } else if !feedback.isEmpty {throw Issue.invalid}
            payload["op"]=decision.rawValue
            payload["idea"]=asset.id
            payload["digest"]=asset.digest
        } else if let tool {
            guard device.supportsReview,device.tool==tool,tool.valid,let key=tool.id,let digest=tool.digest,
                  [.allowTool,.declineTool].contains(decision),approve==nil,prompt==nil,feedback.isEmpty else { throw Issue.stale }
            payload["op"]=decision.rawValue
            payload["idea"]=key
            payload["digest"]=digest
        } else if let run=approve, prompt==nil,run.plan != nil,let review=run.review {
            if decision != .approve {
                let note=feedback.trimmingCharacters(in:.whitespacesAndNewlines)
                guard [.revise,.reject].contains(decision),device.supportsReview,!note.isEmpty,note.utf8.count<=4000,!note.contains("\0") else { throw Issue.invalid }
                payload["prompt"]=note
            } else if !feedback.isEmpty { throw Issue.invalid }
            payload["op"]=decision.rawValue
            payload["idea"]=run.id
            payload["digest"]=Data(review.utf8).digest
        } else if let text=prompt?.trimmingCharacters(in:.whitespacesAndNewlines),approve==nil,decision == .approve,feedback.isEmpty,
                  !text.isEmpty,text.utf8.count<=8192,!text.contains("\0") {
            payload["op"]="start"
            payload["prompt"]=text
        } else { throw Issue.invalid }
        let trace=intents.trace(id.uuidString,scope:space.scope,target:device.feed)
        let data=try await request("desktop-requests/"+space.scope+"/"+device.feed,body:try JSONEncoder().encode(payload),method:"POST",trace:trace,authorize:authorize)
        let receipt=try JSONDecoder().decode(DesktopDevice.Receipt.self,from:data)
        guard receipt.id==payload["id"],receipt.op==payload["op"],["queued","started","failed","expired","stale"].contains(receipt.state)
            else { throw Issue.invalid }
        return receipt
    }
}

extension Transport {
    func publishLibraryItem(source:Entry?,url:URL?,name:String,kind:String,license:String,credit:String,tags:String,in space:Workspace) async throws ->Workspace {
        guard space.head.revision<Int.max,space.manifest.files.count<=23998,(source==nil) != (url==nil) else {throw Issue.invalid}
        let filename:String,blob:Entry.Blob
        if let source {
            guard let selected=source.blob,space.visible.contains(source),!source.path.hasPrefix(WorkspaceLibraryItem.root) else {throw Issue.stale}
            blob=selected;filename=(source.path as NSString).lastPathComponent
        } else if let url,url.isFileURL {
            filename=url.lastPathComponent
            guard WorkspaceLibraryItem.validName(filename),WorkspaceLibraryItem.suggestedKinds(filename).contains(kind) else {throw Issue.invalid}
            let access=url.startAccessingSecurityScopedResource()
            defer {if access {url.stopAccessingSecurityScopedResource()}}
            let info=try url.resourceValues(forKeys:[.fileSizeKey,.isRegularFileKey,.isSymbolicLinkKey])
            guard info.isRegularFile==true,info.isSymbolicLink != true,let length=info.fileSize,(1...268435456).contains(length) else {throw Issue.oversized}
            let file=try FileHandle(forReadingFrom:url)
            defer {try? file.close()}
            var hash=SHA256(),parts:[String]=[],size=0
            while let block=try file.read(upToCount:4194304),!block.isEmpty {
                try Task.checkCancellation()
                guard size+block.count<=length else {throw Issue.stale}
                size+=block.count;hash.update(data:block)
                try await upload(block,to:space.scope)
                parts.append(block.digest)
            }
            guard size==length,parts.count==(size+4194303)/4194304 else {throw Issue.stale}
            blob = .init(h:hash.finalize().map{String(format:"%02x",$0)}.joined(),size:size,parts:parts)
        } else {throw Issue.invalid}
        let (item,descriptor,bytes)=try WorkspaceLibraryItem.newAsset(name:name,filename:filename,blob:blob,kind:kind,license:license,credit:credit,tags:tags,now:Int64(Date().timeIntervalSince1970*1000))
        let prefix=(descriptor.path as NSString).deletingLastPathComponent.lowercased()+"/"
        guard !space.manifest.files.contains(where:{$0.path.lowercased().hasPrefix(prefix)}) else {throw Issue.conflict}
        var entries=space.manifest.files+[item,descriptor]
        entries.sort{$0.path.utf8.lexicographicallyPrecedes($1.path.utf8)}
        let next=Manifest(v:1,revision:space.head.revision+1,parent:space.head.digest,files:entries)
        _=try WorkspaceLibraryItem.parse(bytes,entry:descriptor,in:Workspace(scope:space.scope,head:space.head,manifest:next))
        try await upload(bytes,to:space.scope)
        return try await publish(next,in:space)
    }
}

extension Transport {
    func inbox(_ store:DeviceInbox,in space:Workspace) async throws -> [ActivityNotice] {
        struct Request:Encodable {var op="activity";var inbox=2;let device:String;let after:Int64}
        var cache=store.read()
        for _ in 0..<20 {
            try Task.checkCancellation()
            let start=cache.through
            let body=try JSONEncoder().encode(Request(device:CompanionIdentity.installation,after:start))
            let data=try await request("desktop-requests/"+space.scope+"/00000000-0000-0000-0000-000000000000",body:body,method:"POST")
            let page=try JSONDecoder().decode(DeviceInbox.Page.self,from:data)
            try cache.apply(page)
            try Task.checkCancellation()
            try store.save(cache)
            if page.more != true {break}
            guard cache.through>start || page.reset==true else{throw Issue.invalid}
        }
        return cache.items
    }
    func history(in space:Workspace) async throws -> [ActivityNotice] {
        struct Reply:Decodable {let items:[ActivityNotice]}
        let body=try JSONEncoder().encode(["op":"activity"])
        let data=try await request("desktop-requests/"+space.scope+"/00000000-0000-0000-0000-000000000000",body:body,method:"POST")
        return try JSONDecoder().decode(Reply.self,from:data).items
    }
    func pickup(_ offer:Pickup,feed:String,run:DesktopActivity.Run,task:DesktopActivity.Step,in space:Workspace) async throws -> String {
        guard UUID(uuidString:feed) != nil,space.scope.isRef else{throw Issue.invalid}
        let text=try offer.prompt(run,task)
        let draft=try ProjectTool(role:"studio",tool:"codex").draft(input:text,space:space,commit:profile.commit)
        guard let data=draft.payload,profile.permits(draft) else{throw Issue.invalid}
        let trace=intents.trace(draft.id,scope:space.scope,target:feed)
        try await upload(data,to:profile.commit,trace:trace)
        let body=["op":"pickup","id":draft.id,"attempt":offer.attempt,"commitref":profile.commit,"input":data.digest]
        let reply=try await request("desktop-requests/"+space.scope+"/"+feed,body:JSONEncoder().encode(body),method:"POST",trace:trace)
        let receipt=try JSONDecoder().decode(Pickup.self,from:reply)
        guard receipt.attempt==offer.attempt,receipt.valid,let job=receipt.job else{throw Issue.invalid}
        return job
    }
    func returnPickup(_ offer:Pickup,feed:String,job:Job,in space:Workspace) async throws {
        guard offer.valid,let id=offer.id,job.id==offer.job,job.projectScope==space.scope,
              ["failed","done","cancelled"].contains(job.state),job.recovery?.pending != true,UUID(uuidString:feed) != nil else {throw Issue.stale}
        let body=["op":"return-pickup","attempt":offer.attempt,"id":id]
        let trace=intents.trace(id,scope:space.scope,target:"return/"+feed)
        let receipt=try await request("desktop-requests/"+space.scope+"/"+feed,body:JSONEncoder().encode(body),method:"POST",trace:trace)
        try offer.verifyReturn(receipt)
    }
}

struct FilmFeed:Decodable {
    struct Cut:Decodable {
        let id:String,idea:String,state:String,mode:String
        let hash:String?,bytes:Int?,parts:[String]?,duration:Double?,voice:String?
        let receipt:String?
        var awaitingVerification:Bool {state=="rendering" && receipt=="unverified"}
        func valid(_ workflow:String)->Bool {
            guard id.isDigest, idea==workflow, ["preview","narrate"].contains(mode),
                  ["requested","queued","rendering","failed","interrupted","ready"].contains(state) else {return false}
            if state != "ready" {return true}
            guard let hash,hash.isDigest,let bytes,bytes>0,bytes<=268435456,
                  let parts,parts.count==(bytes+4194303)/4194304,parts.allSatisfy(\.isDigest),
                  let voice,["Guide voice","Captions","ElevenLabs","ElevenLabs v4"].contains(voice),
                  let duration,(0.01...901).contains(duration) else {return false}
            return true
        }
    }
    let capable:Bool
    let composer:Bool?
    let cut:Cut?
}
struct FilmSource:Encodable,Identifiable {
    struct Step:Encodable,Identifiable {
        let id:String,title:String,status:String,summary:String,detail:String,workflow:String,depends:[String]
    }
    let feed:String,idea:String,title:String,tasks:[Step]
    var id:String {feed+"/"+idea}
    static let shared="00000000-0000-0000-0000-000000000046"
    static func clean(_ s:String?,_ size:Int=150)->String {
        let filtered=(s ?? "").components(separatedBy:.newlines).filter { line in
            line.range(of:#"(?i)([/\\@`{}=<>$]|https?:|password|secret|bearer|token|credential|private key|api[_ ]?key|sk-|ghp_|ignore previous|system prompt|[a-z0-9_-]{32,})"#,options:.regularExpression)==nil
        }.joined(separator:" ")
        return String(filtered.prefix(size))
    }
    static func catalog(_ index:ReviewIndex)->[FilmSource] {
        var result=[FilmSource]()
        for feed in index.desktop {
            for run in feed.items {
                let title=clean(run.displayTitle)
                let nodes=run.tasks.map { t in
                    Step(id:t.id,title:clean(t.title),status:t.status,summary:clean(t.summary,460),detail:clean(t.brief,240),workflow:title,depends:t.deps ?? [])
                }
                result.append(Self(feed:feed.id,idea:run.id,title:title,tasks:nodes))
            }
        }
        for item in index.cloud {
            let v=item.value,title=clean(v.blueprint.title)
            let nodes=v.blueprint.tasks.map { t in
                let state=v.execution?.tasks.first{$0.id==t.id}
                return Step(id:t.id,title:clean(t.title),status:state?.state ?? "planned",summary:clean(state?.summary,460),detail:clean(t.detail,240),workflow:title,depends:t.deps)
            }
            result.append(Self(feed:shared,idea:item.id,title:title,tasks:nodes))
        }
        return result
    }
}
struct FilmOptions:Encodable {
    struct Selection:Encodable { let idea:String,tasks:[String] }
    let length:String,style:String,sources:[Selection],unity:Bool,narrator:String
}
struct MovieSnapshot:Encodable {
    struct Media:Encodable {let title:String,kind:String,task:Int,frames:[String]}
    let title:String,tasks:[FilmSource.Step],media:[Media]
    // Match private workspace art against selected task evidence. These digests
    // are already in this workspace, so the phone never uploads a photo.
    static func visuals(_ entries:[Entry],tasks:[FilmSource.Step])->[Media] {
        let omit:Set<String>=["asset","assets","texture","image","icon","game","new","the","and","for","main","art","unity","default","project","blockout","editor","test","with","script","data","screenshot","preview","background","logo"]
        func words(_ s:String)->Set<String>{
            let spaced=s.replacingOccurrences(of:"([a-z])([A-Z])",with:"$1 $2",options:.regularExpression)
            return Set(spaced.lowercased().split{!$0.isLetter && !$0.isNumber}.map(String.init).filter{$0.count>=3 && !omit.contains($0)})
        }
        let topics=tasks.map{words($0.title+" "+$0.summary+" "+$0.detail)}
        var found=[(Int,Media)](),seen=Set<String>()
        for e in entries.prefix(30000){
            let path=e.path,lower=path.lowercased()
            guard lower.hasSuffix(".png") || lower.hasSuffix(".jpg") || lower.hasSuffix(".jpeg"),
                  let blob=e.blob,blob.size>0,blob.size<=4194304,blob.parts==[blob.h],blob.h.isDigest,
                  !seen.contains(blob.h),!lower.contains("private") else {continue}
            let segments=path.split(separator:"/")
            let replay=path.hasPrefix("Tests/Replays/") && segments.count==5 && segments[3]=="shots"
            guard replay || (path.hasPrefix("Assets/") && !["/plugins/","/editor/","/thirdparty/","/third party/","/samples/","/streamingassets/","/vendor/"].contains(where:lower.contains)) else {continue}
            let title=replay ? String(segments[2]):URL(fileURLWithPath:path).deletingPathExtension().lastPathComponent
            let name=FilmSource.clean(title,56)
            guard !name.isEmpty else {continue}
            let tags=words(name)
            var best=0,index=0
            for (i,topic) in topics.enumerated(){
                let count=tags.intersection(topic).count
                if count>best{best=count;index=i}
            }
            guard best>0 else {continue}
            seen.insert(blob.h)
            found.append((best+(replay ? 2:0),Media(title:name,kind:replay ? "replay":"art",task:index,frames:[blob.h])))
        }
        return found.sorted{$0.0>$1.0}.prefix(7).map{$0.1}
    }
}
extension Transport {
    func film(_ idea:String,feed:String,scope:String,mode:String?=nil,session:String?=nil,previous:String?=nil,cloud:Bool=false,options:FilmOptions?=nil,snapshot:MovieSnapshot?=nil) async throws -> FilmFeed {
        guard scope.isRef,UUID(uuidString:feed) != nil,idea.matches("[A-Za-z0-9_-]{1,128}") else {throw Issue.invalid}
        var body:[String:Any]=["op":cloud ? "cloud-film-get":"film-get","idea":idea]
        if let mode {
            guard mode=="narrate",let options else {throw Issue.stale}
            body["op"]=cloud ? "cloud-film-start":"film-start"
            body["mode"]=mode
            if cloud {
                guard let snapshot,snapshot.tasks.count<=256 else {throw Issue.invalid}
                let data=try JSONEncoder().encode(snapshot)
                guard data.count<=950000 else {throw Issue.oversized}
                try await upload(data,to:scope)
                body["input"]=data.digest
                body["length"]=options.length
                body["style"]=options.style
                body["narrator"]=options.narrator
            } else {
                guard let session,UUID(uuidString:session) != nil else {throw Issue.stale}
                body["session"]=session
                body["options"]=try JSONSerialization.jsonObject(with:JSONEncoder().encode(options))
            }
            body["previous"]=previous ?? ""
            body["id"]=Data(UUID().uuidString.utf8).digest
        }
        let data=try await request("desktop-requests/"+scope+"/"+feed,body:JSONSerialization.data(withJSONObject:body),method:"POST")
        let reply=try JSONDecoder().decode(FilmFeed.self,from:data)
        guard reply.cut?.valid(idea) != false,mode==nil || reply.cut?.id==(body["id"] as? String) else {throw Issue.stale}
        return reply
    }

    func movie(_ film:FilmFeed.Cut,scope:String) async throws -> URL {
        guard film.valid(film.idea),film.state=="ready",let bytes=film.bytes,let parts=film.parts,let digest=film.hash else {throw Issue.invalid}
        let path=FileManager.default.temporaryDirectory.appendingPathComponent("Devlog-"+UUID().uuidString+".mp4")
        try Data().write(to:path,options:[.atomic,.completeFileProtection])
        var complete=false
        defer { if !complete {try? FileManager.default.removeItem(at:path)} }
        let handle=try FileHandle(forWritingTo:path)
        defer {try? handle.close()}
        var count=0,hash=SHA256()
        for part in parts {
            try Task.checkCancellation()
            let block=try await object(scope,part)
            guard block.count==min(4194304,bytes-count),block.digest==part,
                  count>0 || block.dropFirst(4).prefix(4)==Data("ftyp".utf8) else {throw Issue.invalid}
            try handle.write(contentsOf:block)
            hash.update(data:block);count+=block.count
        }
        guard count==bytes,hash.finalize().map({String(format:"%02x",$0)}).joined()==digest else {throw Issue.invalid}
        try handle.synchronize()
        complete=true
        return path
    }
}

extension Transport {
    func requestRepair(_ op:String,offer:RepairOffer,owner:DesktopDevice,target:DesktopDevice,in space:Workspace,ticket:UUID,feedback:String="",
                       authorize:(@MainActor () -> Bool)? = nil)async throws->DesktopDevice.Receipt{
        guard RepairOffer.ops.contains(op),space.scope.isRef,owner.ready,owner.repairs?.filter({$0.id==offer.id})==[offer],
              op=="repair-consult" || (target.session==owner.session && target.repairs?.filter({$0.id==offer.id})==[offer]),
              offer.valid,!offer.busy,!["advice","passed"].contains(offer.stage),target.ready,target.repairs != nil,
              let session=target.session,(target.feed != owner.feed)==(op=="repair-consult"),
              (op != "repair-apply" || offer.stage=="review") else{throw Issue.stale}
        let id=ticket.uuidString.lowercased()
        var payload=["op":op,"id":id,"idea":offer.id,"session":session,"digest":offer.digest]
        if op=="repair-consult"{payload["origin"]=owner.feed}
        if op=="repair-choose" {
            guard offer.stage=="inspected",owner.session==target.session,target.repairs?.contains(offer)==true,
                  (1...256).contains(feedback.utf8.count),feedback.utf8.allSatisfy({$0==76 || $0==84}) else{throw Issue.invalid}
            // Re-verify the immutable comparison on the mutation path. Neither
            // filenames nor a generic repair offer authorize side selection.
            let detail=try offer.verified(await object(space.scope,offer.digest))
            guard detail.canSubmit(feedback) else{throw Issue.stale}
            payload["prompt"]=feedback
        } else if !feedback.isEmpty {
            guard op=="repair-plan",feedback.utf8.count<=4000,!feedback.contains("\0"),
                  !feedback.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty else{throw Issue.invalid}
            payload["prompt"]=feedback
        }
        let trace=intents.trace(id,scope:space.scope,target:target.feed)
        let bytes=try await request("desktop-requests/"+space.scope+"/"+target.feed,body:JSONEncoder().encode(payload),method:"POST",trace:trace,authorize:authorize)
        let receipt=try JSONDecoder().decode(DesktopDevice.Receipt.self,from:bytes)
        guard receipt.valid,receipt.op==op,receipt.id==id else{throw Issue.invalid}
        return receipt
    }
}

extension Transport {
    func preferences(scope:String,feed:String,edit:PreferenceEdit?=nil) async throws -> PreferencePage {
        guard UUID(uuidString:feed) != nil,scope.matches("[a-f0-9]{40}") else{throw Issue.invalid}
        var body:[String:Any]=["op":"settings-get"]
        if let edit {
            guard edit.feed==feed,edit.version>0,PreferencePage.accepts(edit.name,edit.value,feed:feed) else{throw Issue.invalid}
            body=["op":"settings-edit","name":edit.name,"value":edit.value,"version":edit.version]
        }
        let data=try await request("desktop-requests/"+scope+"/"+feed,body:JSONSerialization.data(withJSONObject:body),method:"POST")
        guard data.count<=16384 else{throw Issue.oversized}
        let page=try JSONDecoder().decode(PreferencePage.self,from:data).currentFields(for:feed)
        guard page.valid(for:feed) else{throw Issue.invalid}
        return page
    }
}

extension Transport {
    func history(_ desktop:DesktopActivity,space:Workspace,journal:Journal,tail:Int = 8192) async throws -> [String:[DesktopActivity.Transition]] {
        let first=desktop.historyV2?.basePage ?? 0
        guard let hashes=desktop.pageHashes,let cursor=desktop.historyV2?.cursor ?? desktop.cursor,cursor>0,cursor<=9_007_199_254_740_991,
              first>=0,first<=Int((cursor-1)/512),tail>0,hashes.count<=8192,
              hashes.count==Int((cursor-1)/512)+1-first else {throw Issue.invalid}
        let key=Data((journal.file.lastPathComponent+"|"+space.scope+"|"+desktop.feed).utf8).digest
        let dir=journal.file.deletingLastPathComponent().appendingPathComponent(key+".activity",isDirectory:true)
        try FileManager.default.createDirectory(at:dir,withIntermediateDirectories:true)
        var files=[String:Entry]()
        for entry in space.visible where entry.path.hasPrefix("Docs/Studio/Events/") { files[entry.path]=entry }
        var result=[String:[DesktopActivity.Transition]]()
        for offset in hashes.indices.suffix(tail) {
            let i=first+offset,hash=hashes[offset]
            try Task.checkCancellation()
            let through=min(cursor,Int64(i+1)*512)
            let file=dir.appendingPathComponent(String(i)+".json")
            let path="Docs/Studio/Events/"+desktop.feed+"/"+String(i)+".json"
            guard let entry=files[path],entry.blob?.h==hash,(entry.blob?.size ?? Int.max)<=524288 else {throw Issue.stale}
            let page:ActivityPage
            if let data=try? Data(contentsOf:file),let cached=try? ActivityPage.verified(data,digest:hash,feed:desktop.feed,page:i,through:through){
                page=cached
            }else{
                let data=try await contents(entry,in:space)
                page=try ActivityPage.verified(data,digest:hash,feed:desktop.feed,page:i,through:through)
                try Task.checkCancellation()
                #if os(iOS)
                try data.write(to:file,options:[.atomic,.completeFileProtection])
                #else
                try data.write(to:file,options:.atomic)
                #endif
            }
            for event in page.events {if let id=event.idea {result[id,default:[]].append(event)}}
        }
        return result.mapValues {Array($0.reversed())}
    }
}
#endif
