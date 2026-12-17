import Foundation

/// Local command IDs and their contiguous event cursor are one protected file.
/// No credentials, task bodies or device names are stored here.
struct StudioLedger: Codable {
    struct Scope: Codable, Equatable {
        let owner, device, project, target: String
        init(_ owner:String,_ device:String,_ project:String,_ target:String) throws {
            guard [owner,device,project,target].allSatisfy({UUID(uuidString:$0)?.uuidString.lowercased()==$0})
            else {throw Failure.scope}
            self.owner=owner;self.device=device;self.project=project;self.target=target
        }
        var file:String { [owner,device,project,target].joined(separator:"_")+".json" }
    }
    enum Failure: Error { case scope, gap, invalid, busy }
    struct Intent: Codable {
        let id, op: String
        let revision: Int
        let idea, stamp: String?
        let page: Int
        let expires: Date
        var state: String
        var waiting:Bool {state=="pending" || state=="waiting"}
        func body(_ target:String) -> [String:Any] {
            var data:[String:Any]=["op":op,"target":target,"revision":revision,"requestId":id]
            if let idea,let stamp {data["idea"]=idea;data["stamp"]=stamp;data["page"]=page}
            if op.hasPrefix("pause-") {data["defer"]=true}
            return data
        }
        // A timer, reconnect or lost acknowledgement only gets a receipt
        // lookup. Only a deliberate action can submit the saved mutation.
        func outbound(_ target:String,explicitSubmission:Bool=false) -> [String:Any] {
            if explicitSubmission && state=="pending" {return body(target)}
            return ["op":"inspect","target":target,"requestId":id]
        }
        func confirmedState(_ reply:[String:Any],scope:Scope) throws -> String {
            guard reply["projectId"] as? String==scope.project,reply["target"] as? String==scope.target,
                  let proof=reply["request"] as? [String:Any],proof["id"] as? String==id,
                  proof["op"] as? String==op,
                  let state=proof["state"] as? String,
                  ["waiting","started","stale","failed","expired"].contains(state) else{throw Failure.invalid}
            if let idea {
                guard proof["idea"] as? String==idea,proof["stamp"] as? String==stamp else{throw Failure.invalid}
            }
            return state
        }
    }
    let scope:Scope
    private(set) var cursor=0
    private(set) var delivered:Int?
    mutating func acknowledged(_ value:Int) throws {
        guard value<=cursor,value>=0 else {throw Failure.gap}
        delivered=max(delivered ?? 0,value)
    }
    private(set) var saved=0
    private(set) var revision=0
    private(set) var totals:[String:Int]=[:]
    private(set) var intents=[Intent]()

    static func directory() throws -> URL {
        let fm=FileManager.default
        var url=try fm.url(for:.applicationSupportDirectory,in:.userDomainMask,appropriateFor:nil,create:true)
            .appendingPathComponent("studio-commands-v2",isDirectory:true)
        try fm.createDirectory(at:url,withIntermediateDirectories:true)
        var flags=URLResourceValues()
        flags.isExcludedFromBackup=true
        try url.setResourceValues(flags)
        return url
    }
    static func open(_ scope:Scope,at folder:URL) throws -> Self {
        let url=folder.appendingPathComponent(scope.file)
        if !FileManager.default.fileExists(atPath:url.path) {return Self(scope:scope)}
        let data=try Data(contentsOf:url)
        guard data.count<512_000 else{throw Failure.invalid}
        let result=try JSONDecoder().decode(Self.self,from:data)
        guard result.scope==scope else {throw Failure.scope}
        return result
    }
    func save(at folder:URL) throws {
        try JSONEncoder().encode(self).write(to:folder.appendingPathComponent(scope.file),
                                              options:[.atomic,.completeFileProtection])
    }
    mutating func enqueue(_ op:String,_ version:Int,_ row:[String:Any]?,now:Date=Date()) throws -> Intent {
        guard ["pause-auto","resume-auto","pause-workflow","resume-workflow"].contains(op),
              version>=0 else{throw Failure.invalid}
        let idea=row?["idea"] as? String, stamp=row?["stamp"] as? String
        if op.hasSuffix("-workflow") {
            guard let idea,!idea.isEmpty,let stamp,stamp.count==64,row?["controllable"] as? Bool==true else{
                throw Failure.invalid
            }
        } else if row != nil {throw Failure.invalid}
        for n in intents.indices where intents[n].waiting && intents[n].expires<=now {intents[n].state="expired"}
        if let prior=intents.first(where:{$0.waiting && $0.idea==idea}) {
            guard prior.op==op,prior.stamp==stamp else {throw Failure.busy}
            return prior
        }
        intents=intents.filter(\.waiting)+Array(intents.filter{!$0.waiting}.suffix(48))
        guard intents.filter(\.waiting).count<16 else {throw Failure.busy}
        let item=Intent(id:UUID().uuidString.lowercased(),op:op,revision:version,idea:idea,stamp:stamp,
                        page:row?["page"] as? Int ?? 0,expires:now.addingTimeInterval(op.hasPrefix("pause-") ? 86400:60),state:"pending")
        intents.append(item)
        return item
    }
    mutating func accept(_ id:String,_ state:String) throws {
        guard ["waiting","started","stale","failed","expired"].contains(state) else {throw Failure.invalid}
        if let i=intents.firstIndex(where:{$0.id==id}),intents[i].waiting {intents[i].state=state}
    }
    mutating func advance(_ reply:[String:Any],after:Int) throws {
        guard reply["projectId"] as? String==scope.project,reply["target"] as? String==scope.target else {
            throw Failure.scope
        }
        guard let high=reply["highWater"] as? Int, high==reply["sequence"] as? Int,
              let revision=reply["revision"] as? Int,let saved=reply["saved"] as? Int,
              let reset=reply["reset"] as? Bool,let changes=reply["changes"] as? [[String:Any]],
              let total=reply["total"] as? Int,let active=reply["active"] as? Int,active>=0,active<=total,
              reply["complete"] as? Bool==true, changes.count<=50 else{throw Failure.invalid}
        // Overlapping polls must not advance from the wrong predecessor, and
        // a late response can never roll back a previously accepted revision.
        guard after==cursor,high>=cursor,revision>=self.revision else {throw Failure.gap}
        if reset {
            guard changes.isEmpty,reply["snapshot"] as? String != nil else {throw Failure.gap}
        } else {
            guard high-after==changes.count else {throw Failure.gap}
            for (index,row) in changes.enumerated() {
                guard row["sequence"] as? Int==after+index+1 else {throw Failure.gap}
            }
        }
        var copy=self
        for row in changes {
            for proof in row["receipts"] as? [[String:Any]] ?? [] {
                guard let id=proof["id"] as? String,let state=proof["state"] as? String else {throw Failure.invalid}
                try copy.accept(id,state)
            }
        }
        copy.cursor=high;copy.revision=revision;copy.saved=saved
        copy.totals=["active":active,"total":total]
        self=copy
    }
}
#if !STUDIO_LEDGER_TEST
import AuthenticationServices
import CryptoKit
import Security
import UIKit

struct Credential: Codable {
    let subject, access: String
    var refresh: String?
    let expires: Date
}
enum KeyStore {
    private static func query(_ key:String) -> [String:Any] {
        [kSecClass as String:kSecClassGenericPassword, kSecAttrService as String:"studio.mags.companion",
         kSecAttrAccount as String:key]
    }
    static func load(_ key:String) -> Credential? {
        var request=query(key)
        request[kSecReturnData as String]=true
        var value:CFTypeRef?
        guard SecItemCopyMatching(request as CFDictionary,&value)==errSecSuccess, let bytes=value as? Data else { return nil }
        return try? JSONDecoder().decode(Credential.self,from:bytes)
    }
    static func save(_ credential:Credential,key:String) throws {
        let request=query(key)
        let attrs:[String:Any]=[kSecValueData as String:try JSONEncoder().encode(credential),
                                kSecAttrAccessible as String:kSecAttrAccessibleWhenUnlockedThisDeviceOnly]
        let status=SecItemUpdate(request as CFDictionary,attrs as CFDictionary)
        if status==errSecItemNotFound {
            guard SecItemAdd(request.merging(attrs){$1} as CFDictionary,nil)==errSecSuccess else { throw Issue.account }
        } else if status != errSecSuccess { throw Issue.account }
    }
    static func delete(_ key:String) throws {
        let status=SecItemDelete(query(key) as CFDictionary)
        guard status==errSecSuccess || status==errSecItemNotFound else { throw Issue.account }
    }
}

@MainActor final class SignIn:NSObject,ASWebAuthenticationPresentationContextProviding {
    private var session:ASWebAuthenticationSession?
    private let callback="mags-companion://auth/callback"
    func presentationAnchor(for session:ASWebAuthenticationSession) -> ASPresentationAnchor {
        UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first ?? UIWindow()
    }
    private func nonce() throws -> String {
        var bytes=[UInt8](repeating:0,count:32)
        guard SecRandomCopyBytes(kSecRandomDefault,32,&bytes)==errSecSuccess else { throw Issue.invalid }
        return Data(bytes).web64
    }
    func login(_ profile:Profile, create:Bool = false) async throws -> Credential {
        _ = try profile.checked()
        let verifier=try nonce(), state=try nonce()
        let challenge=Data(SHA256.hash(data:Data(verifier.utf8))).web64
        var parts=URLComponents(string:profile.origin+(create ? "/signup" : "/oauth2/authorize"))!
        let fields=["response_type":"code","client_id":profile.clientId,"redirect_uri":callback,
                    "scope":"openid mags/sync","code_challenge":challenge,"code_challenge_method":"S256","state":state]
        parts.queryItems=fields.map { URLQueryItem(name:$0.key,value:$0.value) }
        defer { session=nil }
        let result:URL=try await withCheckedThrowingContinuation { continuation in
            let web=ASWebAuthenticationSession(url:parts.url!,callbackURLScheme:"mags-companion") { url,error in
                if let url { continuation.resume(returning:url) }
                else { continuation.resume(throwing:error ?? Issue.account) }
            }
            web.presentationContextProvider=self
            web.prefersEphemeralWebBrowserSession=true
            session=web
            if !web.start() { continuation.resume(throwing:Issue.account) }
        }
        let query=URLComponents(url:result,resolvingAgainstBaseURL:false)?.queryItems ?? []
        let codes=query.filter { $0.name=="code" }
        let states=query.filter { $0.name=="state" }
        guard result.scheme=="mags-companion",result.host=="auth",result.path=="/callback",
              result.user==nil,result.password==nil,result.port==nil,result.fragment==nil,
              states.count==1,states.first?.value==state,codes.count==1,let code=codes.first?.value,
              !code.isEmpty,!query.contains(where:{$0.name=="error"}) else { throw Issue.account }
        return try await exchange(profile,["grant_type":"authorization_code","code":code,"redirect_uri":callback,"code_verifier":verifier])
    }
    func renew(_ profile:Profile,old:Credential) async throws -> Credential {
        guard let refresh=old.refresh else { throw Issue.account }
        var next=try await exchange(profile,["grant_type":"refresh_token","refresh_token":refresh])
        guard next.subject==old.subject else { throw Issue.account }
        next.refresh=next.refresh ?? refresh
        return next
    }
    private func exchange(_ profile:Profile,_ fields:[String:String]) async throws -> Credential {
        _ = try profile.checked()
        var request=URLRequest(url:URL(string:profile.origin+"/oauth2/token")!,timeoutInterval:20)
        var form=URLComponents()
        form.queryItems=fields.merging(["client_id":profile.clientId]) { $1 }.map { URLQueryItem(name:$0.key,value:$0.value) }
        request.httpBody=form.percentEncodedQuery?.replacingOccurrences(of:"+",with:"%2B").data(using:.utf8)
        request.httpMethod="POST"
        request.setValue("application/x-www-form-urlencoded",forHTTPHeaderField:"Content-Type")
        let (data,response)=try await NoRedirect.session.data(for:request)
        guard (response as? HTTPURLResponse)?.statusCode==200 else { throw Issue.account }
        struct Grant:Decodable { let access_token,token_type:String;let refresh_token:String?;let expires_in:Int }
        struct Claims:Decodable { let sub,client_id,token_use:String }
        let grant=try JSONDecoder().decode(Grant.self,from:data)
        let parts=grant.access_token.split(separator:".")
        guard grant.token_type.lowercased()=="bearer",parts.count==3,(1...3600).contains(grant.expires_in) else { throw Issue.invalid }
        var payload=parts[1].replacingOccurrences(of:"-",with:"+").replacingOccurrences(of:"_",with:"/")
        while payload.count%4 != 0 { payload+="=" }
        guard let body=Data(base64Encoded:payload) else { throw Issue.invalid }
        let claims=try JSONDecoder().decode(Claims.self,from:body)
        guard claims.sub.isLabel,claims.client_id==profile.clientId,claims.token_use=="access" else { throw Issue.account }
        // Only the service can verify a grant. Check access before opening any local account data.
        if profile == AccountCloud.profile {
            let owner = try await AccountCloud.request("/me", token:grant.access_token)
            guard owner["accountId"] as? String == claims.sub else { throw Issue.account }
        } else {
            _ = try await Transport(profile:profile,token:grant.access_token).events(after:0)
        }
        return Credential(subject:claims.sub,access:grant.access_token,refresh:grant.refresh_token,
                          expires:Date().addingTimeInterval(TimeInterval(grant.expires_in)))
    }
}

import SwiftUI

@MainActor final class AccountCloud: ObservableObject {
    nonisolated static let profile = Profile.awsAccount
    private let slot="mags.aws.accounts.v2"
    private let signIn=SignIn()
    @Published private(set) var workspace:Studio?
    @Published var owner:String?
    private var renewal:Task<Credential,Error>?
    private var intents=CompanionIntents()
    @Published private var sessionID=UUID() {didSet {intents=CompanionIntents()}}
    // Local lifetime only. Re-signing in as the same owner retires private views.
    var recoverySession:UUID {sessionID}
    var hasSession:Bool {KeyStore.load(slot) != nil}
    @Published var busy=false
    @Published var notice:String?
    struct ModelChoice: Equatable {
        let id:String
        let revision:Int
    }
    @Published var models=[String:ModelChoice]()
    @Published var github:String?
    @Published var localDevices = [[String:String]]()
    @Published private(set) var runners=[AccountRunner]()
    @Published private(set) var runnerCheck:Date?
    @Published private(set) var studioDevice:String?
    private var recoveringStudio=false
    private var submittingStudio=Set<String>()
    private func studioScope(_ project:String,_ subject:String,_ target:String) throws -> StudioLedger.Scope {
        guard owner==subject,KeyStore.load(slot)?.subject==subject,let device=studioDevice else {throw Issue.account}
        return try StudioLedger.Scope(subject,device,project,target)
    }
    func studioActivity(_ project:String,_ subject:String,_ target:String) async throws -> ([String:Any],[[String:Any]]) {
        let generation=sessionID
        let scope=try studioScope(project,subject,target)
        let folder=try StudioLedger.directory()
        let after=try StudioLedger.open(scope,at:folder).cursor
        let trace=CompanionTrace()
        let data=try await projectRequest(project,subject,"studio",["op":"inspect","target":target,"after":after],trace:trace)
        guard data["online"] as? Bool==true,let first=data["runs"] as? [[String:Any]],
              data["complete"] as? Bool != false else {throw Issue.stale}
        let modern=data["protocol"] as? Int==2
        guard modern || first.count<200 else {throw Issue.stale}
        let pages=data["pagesCount"] as? Int ?? 0
        let expected=data["active"] as? Int
        guard (0...1024).contains(pages) else {throw Issue.invalid}
        var rows=[[String:Any]]()
        for page in 0...pages {
            var items=first
            if page>0 {
                guard let id=data["snapshot"] as? String else {throw Issue.invalid}
                let more=try await projectRequest(project,subject,"studio",["op":"page","target":target,"snapshot":id,"page":page],trace:trace)
                guard more["snapshot"] as? String==id,more["page"] as? Int==page,
                      let runs=more["runs"] as? [[String:Any]] else {throw Issue.stale}
                items=runs
            }
            for var run in items where (run["running"] as? Int ?? 0)>0 && run["paused"] as? Bool==false {
                run["page"]=page;rows.append(run)
            }
            if expected==rows.count {break}
        }
        guard try studioScope(project,subject,target)==scope else {throw Issue.account}
        if modern {
            guard expected==rows.count else {throw Issue.stale}
            var ledger=try StudioLedger.open(scope,at:folder)
            try ledger.advance(data,after:after)
            try ledger.save(at:folder)
            if ledger.delivered != ledger.cursor {
                let cursor=ledger.cursor
                Task { [weak self] in
                    guard let self,self.sessionID==generation else{return}
                    do {
                        let ack=try await self.projectRequest(project,subject,"studio",
                                ["op":"ack","target":target,"cursor":cursor],trace:trace)
                        guard self.sessionID==generation,try self.studioScope(project,subject,target)==scope,
                              let delivered=ack["delivered"] as? Int,delivered>=cursor else{return}
                        var disk=try StudioLedger.open(scope,at:folder)
                        try disk.acknowledged(cursor)
                        try disk.save(at:folder)
                    } catch { /* Retry on the next poll. A delivery receipt never marks events read. */ }
                }
            }
        }
        return (data,rows)
    }
    private func postIntent(_ item:StudioLedger.Intent,_ scope:StudioLedger.Scope,_ folder:URL,
                            explicitSubmission:Bool=false) async throws -> String {
        guard try studioScope(scope.project,scope.owner,scope.target)==scope else {throw Issue.account}
        let body=item.outbound(scope.target,explicitSubmission:explicitSubmission)
        let trace=intents.trace(item.id,scope:scope.project,target:scope.target)
        let reply=try await projectRequest(scope.project,scope.owner,"studio",body,trace:trace)
        guard try studioScope(scope.project,scope.owner,scope.target)==scope else {throw Issue.account}
        let state=try item.confirmedState(reply,scope:scope)
        var db=try StudioLedger.open(scope,at:folder)
        try db.accept(item.id,state)
        try db.save(at:folder)
        return state
    }
    func studioChange(_ project:String,_ subject:String,_ target:String,_ op:String,_ run:[String:Any]?) async throws {
        let scope=try studioScope(project,subject,target)
        let folder=try StudioLedger.directory()
        let view=try await projectRequest(project,subject,"studio",["op":"inspect","target":target])
        guard try studioScope(project,subject,target)==scope,
              view["target"] as? String==target,
              let revision=view["revision"] as? Int,view["online"] as? Bool==true ||
              (op.hasPrefix("pause-") && view["snapshot"] as? String != nil) else {throw Issue.stale}
        var ledger=try StudioLedger.open(scope,at:folder)
        let intent=try ledger.enqueue(op,revision,run)
        // Two visible views can resolve the same pending ticket while the
        // first sender is suspended. A second tap cannot start another send.
        guard submittingStudio.insert(intent.id).inserted else {throw Issue.busy}
        defer {submittingStudio.remove(intent.id)}
        try ledger.save(at:folder)
        for i in 0..<30 {
            try Task.checkCancellation()
            guard try studioScope(project,subject,target)==scope else {throw Issue.account}
            var disk=try StudioLedger.open(scope,at:folder)
            guard let current=disk.intents.first(where:{$0.id==intent.id}) else {throw Issue.stale}
            if current.state=="started" {return}
            guard current.waiting else {throw Issue.stale}
            do {
                let state=try await postIntent(current,scope,folder,explicitSubmission:i==0)
                if state=="started" {return}
                guard state=="waiting" else {throw Issue.stale}
                if view["online"] as? Bool != true {throw Issue.busy}
            } catch let conflict as ActionConflict {
                guard try studioScope(project,subject,target)==scope,conflict.rejected==intent.id else{throw Issue.account}
                disk=try StudioLedger.open(scope,at:folder)
                try disk.accept(intent.id,"stale");try disk.save(at:folder)
                throw conflict
            } catch is URLError where i<2 {
                // Look up the original receipt even if the first reply never arrived.
            }
            try await Task.sleep(for:.seconds(2))
        }
        throw Issue.busy
    }
    private func recoverCommands() async {
        guard !recoveringStudio,let owner,let device=studioDevice,let folder=try? StudioLedger.directory(),
              let files=try? FileManager.default.contentsOfDirectory(at:folder,includingPropertiesForKeys:nil) else{return}
        let generation=sessionID
        recoveringStudio=true
        defer {recoveringStudio=false}
        for file in files where file.lastPathComponent.hasPrefix(owner+"_"+device+"_") {
            let ids=file.deletingPathExtension().lastPathComponent.split(separator:"_").map(String.init)
            guard ids.count==4,let scope=try? studioScope(ids[2],owner,ids[3]),
                  let saved=try? StudioLedger.open(scope,at:folder) else {continue}
            for item in saved.intents where item.waiting && item.expires>Date() {
                guard generation==sessionID,!Task.isCancelled else{return}
                do {
                    let state=try await postIntent(item,scope,folder)
                    guard sessionID==generation else {return}
                    if state=="started" {notice="The desktop confirmed a saved workflow change."}
                    else if state != "waiting" {notice="A saved workflow change was not applied. Check the latest desktop status."}
                } catch Issue.conflict {
                    guard generation==sessionID else{return}
                    notice="A saved desktop change is unconfirmed. Refresh desktop status before deciding again."
                } catch {continue}
            }
        }
    }
    private var runnerEpoch=UUID()
    func loadRunners() async throws {
        let epoch=UUID()
        runnerEpoch=epoch
        let generation=sessionID
        guard let expected=owner else{throw Issue.account}
        let data=try await Self.request("/me",token:token())
        guard generation==sessionID, owner==expected,data["accountId"] as? String==expected,KeyStore.load(slot)?.subject==expected else{throw Issue.account}
        guard epoch==runnerEpoch else{throw CancellationError()}
        try updateRunners(data)
        Task { [weak self] in await self?.recoverCommands() }
    }
    private func updateRunners(_ data:[String:Any]) throws {
        studioDevice=(data["devices"] as? [[String:Any]])?.first(where:{$0["current"] as? Bool==true})?["id"] as? String
        guard let records=data["runners"] as? [[String:Any]],let clock=data["serverTime"] as? Int else{
            runnerCheck=nil;runners=[];return
        }
        let items=try JSONDecoder().decode([AccountRunner].self,from:JSONSerialization.data(withJSONObject:records))
        guard Set(items.map(\.id)).count==items.count else{throw Issue.invalid}
        runners=items.map{$0.relative(to:clock)}
        runnerCheck=Date()
    }
    func title(_ id:String)->String {projects.first{$0["projectId"]==id}?["name"] ?? "Another project"}
    var onlineRunners:[AccountRunner] {
        guard let stamp=runnerCheck,Date().timeIntervalSince(stamp)<45 else{return []}
        return runners.filter{$0.available}
    }
    @Published var repository = [String:[String:String]]()
    @Published var projects=[[String:String]]()
    @Published var devices=[String]()
    @Published var revisions=[String:Int]()
    @Published var connected=Set<String>()
    private var pending:(String,String)?
    static func request(_ path:String,token:String,method:String="GET",body:[String:Any]?=nil,
                        trace:CompanionTrace=CompanionTrace()) async throws -> [String:Any] {
        let req=try Transport.accountRequest(path,token:token,method:method,body:body,trace:trace)
        let (data,response)=try await NoRedirect.session.data(for:req)
        guard let res=response as? HTTPURLResponse,res.url==req.url else{throw Issue.invalid}
        if res.statusCode==409 {
            if method=="POST",let conflict=ActionConflict.studio(data,path:path,body:body) {throw conflict}
            throw Issue.conflict
        }
        if res.statusCode==401 {throw Issue.account}
        guard res.statusCode==200 else{throw Issue.server(res.statusCode)}
        guard data.count<2_000_000,let json=try JSONSerialization.jsonObject(with:data) as? [String:Any] else{throw Issue.invalid}
        return json
    }
    func perform(_ operation:() async throws -> Void) async {
        guard !busy else{return}
        busy=true;notice=nil
        defer {busy=false}
        do {try await operation()}
        catch let error as ASWebAuthenticationSessionError where error.code == .canceledLogin {}
        catch let conflict as ActionConflict {notice=conflict.message}
        catch Issue.conflict {notice="A newer change was saved. Refresh and review it before trying again."}
        catch let error as Issue {notice=error.localizedDescription}
        catch {notice="Couldn’t sync your account. Check your connection or sign in again."}
    }
    enum Step:String {case signIn="Sign in",signUp="Create account",verify="Verify email",forgot="Send reset code",reset="Reset password",mfa="Verify sign-in"}
    @Published var step:Step = .signIn
    @Published private(set) var setupKey:String?
    private var session:String?
    private var username=""
    private var address=""
    func change(_ next:Step){
        session=nil;setupKey=nil;username="";address="";notice=nil;step=next
    }
    private func idp(_ method:String,_ fields:[String:Any]) async throws -> [String:Any] {
        let url=URL(string:"https://cognito-idp.us-east-1.amazonaws.com/")!
        var req=URLRequest(url:url,cachePolicy:.reloadIgnoringLocalCacheData,timeoutInterval:18)
        req.httpMethod="POST"
        req.setValue("application/x-amz-json-1.1",forHTTPHeaderField:"Content-Type")
        req.setValue("AWSCognitoIdentityProviderService."+method,forHTTPHeaderField:"X-Amz-Target")
        req.httpBody=try JSONSerialization.data(withJSONObject:fields)
        let (bytes,response)=try await NoRedirect.session.data(for:req)
        guard let res=response as? HTTPURLResponse,res.url==url,bytes.count<100000,
              let data=try JSONSerialization.jsonObject(with:bytes) as? [String:Any] else {throw Issue.account}
        if res.statusCode != 200 {
            let kind=(data["__type"] as? String ?? "").split(separator:"#").last
            switch kind {
            case "UserNotConfirmedException":throw LoginIssue.verify
            case "TooManyRequestsException","LimitExceededException":throw LoginIssue.wait
            case "CodeMismatchException","ExpiredCodeException":throw LoginIssue.invalidCode
            case "InvalidPasswordException":throw LoginIssue.password
            default:throw Issue.account
            }
        }
        return data
    }
    private enum LoginIssue: Error {case verify,wait,invalidCode,password}
    private func credential(_ response:[String:Any]) async throws -> Credential {
        guard let grant=response["AuthenticationResult"] as? [String:Any],
              let token=grant["AccessToken"] as? String,let refresh=grant["RefreshToken"] as? String,
              let expires=grant["ExpiresIn"] as? Int,(1...3600).contains(expires) else {throw Issue.account}
        let me=try await Self.request("/me",token:token)
        guard let id=me["accountId"] as? String,UUID(uuidString:id) != nil else{throw Issue.account}
        return Credential(subject:id,access:token,refresh:"native:"+refresh,expires:Date().addingTimeInterval(Double(expires)))
    }
    func authenticate(email:String,password:String,code:String,resend:Bool=false) async {
        await perform {
            let client=Self.profile.clientId
            let name=email.trimmingCharacters(in:.whitespacesAndNewlines)
            let otp=code.trimmingCharacters(in:.whitespacesAndNewlines)
            do{
                let result:[String:Any]
                switch step {
                case .signUp:
                    _=try await idp("SignUp",["ClientId":client,"Username":name,"Password":password,"UserAttributes":[["Name":"email","Value":name]]])
                    address=name; step = .verify;notice="Enter the code we emailed you.";return
                case .verify:
                    if resend {
                        _=try await idp("ResendConfirmationCode",["ClientId":client,"Username":address])
                        notice="Check your email for the new code.";return
                    }
                    _=try await idp("ConfirmSignUp",["ClientId":client,"Username":address,"ConfirmationCode":otp])
                    change(.signIn);notice="Email verified. Sign in to set up your authenticator.";return
                case .forgot:
                    _=try await idp("ForgotPassword",["ClientId":client,"Username":name])
                    address=name; step = .reset; notice="Use the code in your email to reset your password.";return
                case .reset:
                    _=try await idp("ConfirmForgotPassword",["ClientId":client,"Username":address,"Password":password,"ConfirmationCode":otp])
                    change(.signIn);notice="Password updated. Sign in again.";return
                case .signIn:
                    result=try await idp("InitiateAuth",["AuthFlow":"USER_PASSWORD_AUTH","ClientId":client,"AuthParameters":["USERNAME":name,"PASSWORD":password]])
                case .mfa:
                    guard var current=session,!username.isEmpty else{throw Issue.account}
                    let setup=setupKey != nil
                    var answers=["USERNAME":username]
                    if setup{
                        let v=try await idp("VerifySoftwareToken",["Session":current,"UserCode":otp])
                        guard v["Status"] as? String=="SUCCESS",let s=v["Session"] as? String else{throw LoginIssue.invalidCode}
                        current=s
                    }else{answers["SOFTWARE_TOKEN_MFA_CODE"]=otp}
                    result=try await idp("RespondToAuthChallenge",["ClientId":client,"Session":current,"ChallengeName":setup ? "MFA_SETUP":"SOFTWARE_TOKEN_MFA","ChallengeResponses":answers])
                }
                if let challenge=result["ChallengeName"] as? String{
                    let fields=result["ChallengeParameters"] as? [String:String]
                    username=fields?["USERNAME"] ?? fields?["USER_ID_FOR_SRP"] ?? name
                    guard let next=result["Session"] as? String else{throw Issue.account}
                    if challenge=="MFA_SETUP" {
                        let v=try await idp("AssociateSoftwareToken",["Session":next])
                        guard let key=v["SecretCode"] as? String,let s=v["Session"] as? String else{throw Issue.account}
                        setupKey=key;session=s
                    }else if challenge=="SOFTWARE_TOKEN_MFA" {session=next;setupKey=nil}
                    else{throw Issue.account}
                    step = .mfa;return
                }
                let grant=try await credential(result)
                try KeyStore.save(grant,key:slot)
                sessionID=UUID();studioDevice=nil;runnerEpoch=UUID()
                change(.signIn)
                try await refresh(register:true)
            }catch LoginIssue.verify{address=name;step = .verify;notice="Verify your email first."}
            catch LoginIssue.wait{notice="Too many attempts. Wait a few minutes before retrying."}
            catch LoginIssue.invalidCode{notice="That code is incorrect or expired. Try a fresh one."}
            catch LoginIssue.password{notice="Choose a longer password with a number, symbol and mixed case."}
            catch{notice="Couldn’t verify your account. Check your details and connection, or start sign-in again."}
        }
    }
    // The review, file and workflow monitors can all hit token expiry at once.
    // Rotate the refresh credential once and reject late replies after sign-out.
    func token() async throws -> String {
        guard let saved=KeyStore.load(slot),owner==nil || saved.subject==owner else{throw Issue.account}
        if saved.expires.timeIntervalSinceNow>=60 {return saved.access}
        let generation=sessionID
        if let renewal {
            let fresh=try await renewal.value
            guard sessionID==generation,fresh.subject==saved.subject else{throw Issue.account}
            return fresh.access
        }
        let task=Task { () throws -> Credential in
            let next:Credential
            if let refresh=saved.refresh,refresh.hasPrefix("native:") {
                let grant=try await idp("GetTokensFromRefreshToken",["ClientId":Self.profile.clientId,"RefreshToken":String(refresh.dropFirst(7))])
                next=try await credential(grant)
            } else {next=try await signIn.renew(Self.profile,old:saved)}
            try Task.checkCancellation()
            guard generation==sessionID,next.subject==saved.subject,KeyStore.load(slot)?.access==saved.access else{throw Issue.account}
            try KeyStore.save(next,key:slot)
            return next
        }
        renewal=task
        defer {if generation==sessionID {renewal=nil}}
        return try await task.value.access
    }
    func openProject(_ id:String,alerts:PhoneAlerts) async {
        await perform {
            let generation=sessionID
            guard let subject=owner,let row=projects.first(where:{$0["projectId"]==id && $0["status"]=="READY"}),
                  let name=row["workspace"] else {throw Issue.account}
            guard workspace?.busy != true else {throw Issue.busy}
            if workspace?.profile?.projectID==id {return}
            let p=try Profile.accountProject(id)
            let access=try await token()
            let api=Transport(profile:p,token:access)
            let base=try await api.checkConnection(name)
            try Task.checkCancellation()
            guard generation==sessionID,let grant=KeyStore.load(slot),grant.subject==subject,owner==subject else {throw Issue.account}
            guard workspace?.busy != true else {throw Issue.busy}
            let next=Studio()
            next.projectTitle=row["name"]
            try next.open(p,name:name,grant:grant,workspace:base) { [weak self] in
                guard let self,self.sessionID==generation,self.owner==subject,self.workspace?.profile==p else {throw Issue.account}
                let token=try await self.token()
                guard self.sessionID==generation,self.owner==subject,self.workspace?.profile==p else {throw Issue.account}
                return token
            }
            workspace?.disconnect()
            alerts.destination=nil
            workspace=next
        }
    }
    func leave(_ alerts:PhoneAlerts) async {
        guard !busy,workspace?.busy != true else{return}
        busy=true
        if let workspace {
            workspace.monitor(false)
            if alerts.enabled {await alerts.turnOff(workspace)}
            alerts.destination=nil
        }
        busy=false
        await logout()
        if owner != nil {workspace?.monitor(true)}
    }
    func refresh(register:Bool=false) async throws {
        guard KeyStore.load(slot) != nil else{return}
        let generation=sessionID
        let access=try await token()
        guard generation==sessionID else{throw Issue.account}
        if register { _ = try await Self.request("/devices",token:access,method:"POST",body:["name":UIDevice.current.model]) }
        let data=try await Self.request("/me",token:access)
        let keys=try await Self.request("/credentials",token:access)
        let link=try await Self.request("/github",token:access)
        guard generation==sessionID,let id=data["accountId"] as? String,KeyStore.load(slot)?.subject==id,owner==nil || owner==id else{throw Issue.account}
        github=(link["connected"] as? Bool)==true ? link["login"] as? String : nil
        owner=id
        models=(data["models"] as? [String:[String:Any]] ?? [:]).compactMapValues { row in
            guard let model=row["model"] as? String, let rev=row["revision"] as? Int else{return nil}
            return ModelChoice(id:model,revision:rev)
        }
        let items=data["projects"] as? [[String:Any]] ?? []
        repository=[:]
        for item in items {
            if let id=item["projectId"] as? String,let value=item["repository"] as? [String:Any] {
                repository[id]=value.compactMapValues{$0 as? String}
            }
        }
        try updateRunners(data)
        localDevices=(data["devices"] as? [[String:Any]] ?? []).compactMap { item in
            guard let pid=item["localProject"] as? String,let id=item["id"] as? String else{return nil}
            return ["project":pid,"id":id,"name":item["name"] as? String ?? "Mac"]
        }
        projects=items.map { $0.compactMapValues { $0 as? String } }
        devices=(data["devices"] as? [[String:Any]] ?? []).compactMap{$0["name"] as? String}
        revisions=keys.compactMapValues {($0 as? [String:Any])?["revision"] as? Int}
        connected=Set(keys.keys.filter{(keys[$0] as? [String:Any])?["connected"] as? Bool == true})
        Task { [weak self] in await self?.recoverCommands() }
    }
    func setModel(_ mode:String,_ model:String,_ revision:Int,_ subject:String) async throws {
        guard owner==subject, ["local","api"].contains(mode) else{throw Issue.account}
        _ = try await Self.request("/models/"+mode,token:token(),method:"POST",body:["revision":revision,"model":model])
        try await refresh()
    }
    func projectRequest(_ id:String,_ subject:String,_ endpoint:String,_ body:[String:Any]?=nil,
                        trace:CompanionTrace=CompanionTrace()) async throws -> [String:Any] {
        let generation=sessionID
        guard owner==subject, UUID(uuidString:id)?.uuidString.lowercased()==id,
              projects.contains(where:{$0["projectId"]==id}) else {throw Issue.account}
        let access=try await token()
        guard generation==sessionID,owner==subject,KeyStore.load(slot)?.subject==subject else{throw Issue.account}
        let data:[String:Any]
        do {
            data=try await Self.request("/projects/"+id+"/"+endpoint, token:access,method:body==nil ? "GET":"POST",body:body,trace:trace)
        } catch let conflict as ActionConflict {
            guard !Task.isCancelled,generation==sessionID,owner==subject,KeyStore.load(slot)?.subject==subject,
                  projects.contains(where:{$0["projectId"]==id}) else {throw Issue.account}
            throw conflict
        }
        guard generation==sessionID,owner==subject,KeyStore.load(slot)?.subject==subject else{throw Issue.account}
        if endpoint=="studio" {
            guard data["projectId"] as? String==id else{throw Issue.stale}
            if let target=data["target"] as? String, target != body?["target"] as? String {throw Issue.stale}
        }
        return data
    }
    func create(_ name:String) async throws {
        if pending?.0 != name {pending=(name,UUID().uuidString.lowercased())}
        guard let pending else{return}
        _ = try await Self.request("/projects",token:token(),method:"POST",body:["name":name,"requestId":pending.1],
                                   trace:intents.trace(pending.1,scope:"create"))
        self.pending=nil
        try await refresh()
    }
    func save(_ provider:String,_ value:String?,_ revision:Int) async throws {
        var body:[String:Any]=["revision":revision]
        if let value {body["value"]=value}
        _ = try await Self.request("/credentials/"+provider,token:token(),method:value==nil ? "DELETE":"PUT",body:body)
        try await refresh()
    }
    func logout() async {
        await perform {
            let grant=KeyStore.load(slot)
            try KeyStore.delete(slot)
            sessionID=UUID()
            renewal?.cancel();renewal=nil
            workspace?.disconnect();workspace=nil
            owner=nil;studioDevice=nil;runnerEpoch=UUID();runnerCheck=nil;runners=[];models=[:];github=nil;devices=[];localDevices=[];repository=[:];projects=[];connected=[];revisions=[:];pending=nil
            if let grant {
                do { _ = try await Self.request("/logout",token:grant.access,method:"POST",body:[:]) }
                catch {notice="Signed out on this device. Couldn’t remove the cloud session."}
            }
        }
    }
}

struct AccountRunner:Decodable,Identifiable {
    struct Copy:Decodable,Identifiable {
        let project,feed:String
        var expires:Int
        let running:Int?
        let auto:Bool?
        var id:String {project+"/"+feed}
        var busy:Bool {(running ?? 0)>0 || auto==true}
        var live:Bool {expires>Int(Date().timeIntervalSince1970)}
    }
    let name,id:String
    var copies:[Copy]
    var localProjects:[String]?
    var expires:Int?
    var inventory:Bool {(expires ?? 0)>Int(Date().timeIntervalSince1970) && localProjects != nil}
    var available:Bool {inventory || copies.contains(where:{$0.live})}
    func status(for project:String)->String {
        if !available {return "Offline"}
        if copies.contains(where:{$0.project==project && $0.live}) {return "Connected"}
        if !inventory {return "Checking local copy"}
        return localProjects?.contains(project)==true ? "Connecting to project":"No local copy"
    }
    func relative(to clock:Int)->Self {
        var value=self
        let offset=Int(Date().timeIntervalSince1970)-clock
        value.expires=expires.map{$0+offset}
        for i in value.copies.indices {value.copies[i].expires+=offset}
        return value
    }
}

#endif

#if !STUDIO_LEDGER_TEST
extension AccountCloud {
    func recoveryTargets(_ project:String,owner subject:String) async throws -> [JobRecovery.Target] {
        let generation=sessionID
        guard owner==subject,workspace?.profile?.projectID==project else{throw Issue.account}
        let access=try await token()
        guard sessionID==generation,owner==subject else{throw Issue.account}
        let payload=try await Self.request("/me",token:access)
        guard sessionID==generation,owner==subject,KeyStore.load(slot)?.subject==subject,
              workspace?.profile?.projectID==project else{throw Issue.account}
        let inventory:JobRecovery.Inventory=try JobRecovery.decode(payload)
        return try inventory.eligible(owner:subject,project:project)
    }
}

import LocalAuthentication

// Approval never transfers this phone's access or refresh credential to a computer.
extension AccountCloud {
    func desktopLogin(_ code: String, action: String, ticket: String?, subject: String) async throws -> [String: Any] {
        let generation = sessionID
        let access = try await token()
        guard owner == subject, generation == sessionID, KeyStore.load(slot)?.subject == subject else { throw Issue.account }
        var body = ["code": code, "action": action]
        if let ticket { body["ticket"] = ticket }
        let response = try await Self.request("/desktop-login", token: access, method: "POST", body: body)
        guard owner == subject, generation == sessionID else { throw Issue.account }
        return response
    }
}

struct MacSignInButton: View {
    @EnvironmentObject private var account: AccountCloud
    @State private var showing = false
    var body: some View {
        Button { showing = true } label: {
            Label("Approve Mac sign-in", systemImage: "desktopcomputer.and.arrow.down")
        }
        .sheet(isPresented: $showing) {
            if let owner = account.owner {
                MacSignInSheet(subject: owner).id(owner).environmentObject(account)
            }
        }
    }
}

private struct MacSignInSheet: View {
    struct Request {
        let name: String
        let ticket: String
        let expires: Date
    }
    @EnvironmentObject private var account: AccountCloud
    @Environment(\.dismiss) private var dismiss
    let subject: String
    @State private var input = ""
    @State private var preview: Request?
    @State private var busy = false
    @State private var outcome: String?
    @State private var problem: String?
    private var code: String {
        input.uppercased().filter { !($0.isWhitespace || $0 == "-") }
    }
    var body: some View {
        NavigationStack {
            List {
                if let outcome {
                    Section {
                        Label(outcome, systemImage: "checkmark.circle.fill").font(.headline)
                    }
                } else if let request = preview {
                    Section("Sign in this Mac?") {
                        Label(request.name, systemImage: "desktopcomputer").font(.headline)
                        Text(code).font(.title3.monospaced())
                        if let github = account.github { LabeledContent("GitHub", value: github) }
                        Text("This computer will have access to your MAGS account and projects. Only approve if you requested this sign-in and the code matches.")
                        TimelineView(.periodic(from: .now, by: 1)) { context in
                            if context.date < request.expires {
                                HStack { Text("Expires in"); Text(request.expires, style: .timer).monospacedDigit() }
                                Button("Approve sign-in") { submit("approve") }.buttonStyle(.borderedProminent)
                            } else {
                                Text("Request expired. Get a new code from your Mac.").foregroundStyle(.orange)
                            }
                        }
                        Button("Deny sign-in", role: .destructive) { submit("deny") }
                        Button("Enter another code") { input = ""; preview = nil; problem = nil }
                    }
                } else {
                    Section {
                        TextField("Mac code", text: $input)
                            .autocorrectionDisabled().textInputAutocapitalization(.characters)
                            .keyboardType(.asciiCapable).font(.title3.monospaced())
                        Button("Review request") { submit("preview") }.disabled(code.count != 12)
                    } header: { Text("Sign-in code") } footer: {
                        Text("Enter the 12-character code for the Mac you’re signing in. Never approve a request you didn’t start.")
                    }
                }
                if busy { ProgressView() }
                if let problem { Text(problem).foregroundStyle(.orange) }
            }
            .disabled(busy)
            .navigationTitle("Mac sign-in").navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) {
                Button(outcome == nil ? "Cancel" : "Done") { dismiss() }.disabled(busy)
            } }
            .interactiveDismissDisabled(busy)
        }
    }
    private func submit(_ action: String) {
        guard !busy else { return }
        busy = true
        problem = nil
        let entry = code
        let request = preview
        Task { @MainActor in
            defer { busy = false }
            if action == "approve" {
                guard let request, request.expires > Date() else { return }
                do {
                    let ok = try await LAContext().evaluatePolicy(.deviceOwnerAuthentication,
                        localizedReason: "Sign \(request.name) into your MAGS account")
                    guard ok else { return }
                } catch {
                    problem = "Sign-in wasn’t approved. Unlock this iPhone to try again."
                    return
                }
            }
            do {
                let data = try await account.desktopLogin(entry, action: action, ticket: request?.ticket, subject: subject)
                if action == "preview", let name = data["name"] as? String, let ticket = data["ticket"] as? String,
                   let seconds = data["seconds"] as? Int, (1...900).contains(seconds) {
                    preview = Request(name: name, ticket: ticket, expires: Date().addingTimeInterval(Double(seconds)))
                } else if action == "approve", data["state"] as? String == "approved" {
                    outcome = "Approved. Your Mac can now finish signing in."
                } else if action == "deny", data["state"] as? String == "denied" {
                    outcome = "Sign-in denied."
                } else { throw Issue.invalid }
            } catch {
                problem = "Couldn’t confirm this request. Check the code, account and connection. Expired or used codes can’t be approved."
            }
        }
    }
}
#endif
