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
    @Published var owner:String?
    @Published var busy=false
    @Published var notice:String?
    struct ModelChoice: Equatable {
        let id:String
        let revision:Int
    }
    @Published var models=[String:ModelChoice]()
    @Published var github:String?
    @Published var projects=[[String:String]]()
    @Published var devices=[String]()
    @Published var revisions=[String:Int]()
    @Published var connected=Set<String>()
    private var pending:(String,String)?
    static func request(_ path:String,token:String,method:String="GET",body:[String:Any]?=nil) async throws -> [String:Any] {
        let url=URL(string:profile.api+path)!
        var req=URLRequest(url:url,cachePolicy:.reloadIgnoringLocalCacheData,timeoutInterval:20)
        req.setValue("Bearer "+token,forHTTPHeaderField:"Authorization")
        req.httpMethod=method
        if let body {
            req.setValue("application/json",forHTTPHeaderField:"Content-Type")
            req.httpBody=try JSONSerialization.data(withJSONObject:body)
        }
        let (data,response)=try await NoRedirect.session.data(for:req)
        guard let res=response as? HTTPURLResponse,res.url==url else{throw Issue.invalid}
        if res.statusCode==409 {throw Issue.conflict}
        guard res.statusCode==200,data.count<2_000_000,let json=try JSONSerialization.jsonObject(with:data) as? [String:Any] else{throw Issue.account}
        return json
    }
    func perform(_ operation:() async throws -> Void) async {
        guard !busy else{return}
        busy=true;notice=nil
        defer {busy=false}
        do {try await operation()}
        catch let error as ASWebAuthenticationSessionError where error.code == .canceledLogin {}
        catch Issue.conflict {notice="A newer change was saved. Refresh and review it before trying again."}
        catch {notice="Couldn’t sync your account. Check your connection or sign in again."}
    }
    func login(_ create:Bool) async {
        await perform {
            let grant=try await signIn.login(Self.profile,create:create)
            try KeyStore.save(grant,key:slot)
            try await refresh(register:true)
        }
    }
    func token() async throws -> String {
        guard var saved=KeyStore.load(slot),owner==nil || saved.subject==owner else{throw Issue.account}
        if saved.expires.timeIntervalSinceNow<45 {
            saved=try await signIn.renew(Self.profile,old:saved)
            try KeyStore.save(saved,key:slot)
        }
        return saved.access
    }
    func refresh(register:Bool=false) async throws {
        guard KeyStore.load(slot) != nil else{return}
        let access=try await token()
        if register { _ = try await Self.request("/devices",token:access,method:"POST",body:["name":UIDevice.current.model]) }
        let data=try await Self.request("/me",token:access)
        let keys=try await Self.request("/credentials",token:access)
        let link=try await Self.request("/github",token:access)
        github=(link["connected"] as? Bool)==true ? link["login"] as? String : nil
        guard let id=data["accountId"] as? String,KeyStore.load(slot)?.subject==id else{throw Issue.account}
        owner=id
        models=(data["models"] as? [String:[String:Any]] ?? [:]).compactMapValues { row in
            guard let model=row["model"] as? String, let rev=row["revision"] as? Int else{return nil}
            return ModelChoice(id:model,revision:rev)
        }
        projects=(data["projects"] as? [[String:Any]] ?? []).map { $0.compactMapValues { $0 as? String } }
        devices=(data["devices"] as? [[String:Any]] ?? []).compactMap{$0["name"] as? String}
        revisions=keys.compactMapValues {($0 as? [String:Any])?["revision"] as? Int}
        connected=Set(keys.keys.filter{(keys[$0] as? [String:Any])?["connected"] as? Bool == true})
    }
    func setModel(_ mode:String,_ model:String,_ revision:Int,_ subject:String) async throws {
        guard owner==subject, ["local","api"].contains(mode) else{throw Issue.account}
        _ = try await Self.request("/models/"+mode,token:token(),method:"POST",body:["revision":revision,"model":model])
        try await refresh()
    }
    func projectRequest(_ id:String,_ subject:String,_ endpoint:String,_ body:[String:Any]?=nil) async throws -> [String:Any] {
        guard owner==subject, UUID(uuidString:id)?.uuidString.lowercased()==id,
              projects.contains(where:{$0["projectId"]==id}) else {throw Issue.account}
        let access=try await token()
        guard owner==subject,KeyStore.load(slot)?.subject==subject else{throw Issue.account}
        let data=try await Self.request("/projects/"+id+"/"+endpoint, token:access,method:body==nil ? "GET":"POST",body:body)
        guard owner==subject,KeyStore.load(slot)?.subject==subject else{throw Issue.account}
        return data
    }
    func create(_ name:String) async throws {
        if pending?.0 != name {pending=(name,UUID().uuidString.lowercased())}
        guard let pending else{return}
        _ = try await Self.request("/projects",token:token(),method:"POST",body:["name":name,"requestId":pending.1])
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
            owner=nil;models=[:];github=nil;devices=[];projects=[];connected=[];revisions=[:];pending=nil
            if let grant {
                do { _ = try await Self.request("/logout",token:grant.access,method:"POST",body:[:]) }
                catch {notice="Signed out on this device. Couldn’t remove the cloud session."}
            }
        }
    }
}
