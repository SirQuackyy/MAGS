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
    func login(_ profile:Profile) async throws -> Credential {
        _ = try profile.checked()
        let verifier=try nonce(), state=try nonce()
        let challenge=Data(SHA256.hash(data:Data(verifier.utf8))).web64
        var parts=URLComponents(string:profile.origin+"/oauth2/authorize")!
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
        _ = try await Transport(profile:profile,token:grant.access_token).events(after:0)
        return Credential(subject:claims.sub,access:grant.access_token,refresh:grant.refresh_token,
                          expires:Date().addingTimeInterval(TimeInterval(grant.expires_in)))
    }
}
