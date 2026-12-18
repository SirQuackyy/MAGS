// swiftc -D COMPANION_TEST -D ALERT_BINDING_TEST MAGS/{Project,Transport,Notifications}.swift Tests/AlertBinding.swift -o "$TMPDIR/check-alerts"
// Set MAGS_TEST_ALERT_WIRE to the offline push-environment.test.mjs output
// to test actual account ingress, queue and APNs payloads through this decoder.
import Foundation

@main struct CheckAlertBinding {
    static let device="00000000-0000-4000-8000-000000000002"
    static let token=String(repeating:"ba",count:32)
    static func main() async throws {
        let profile=try Profile.accountProject("00000000-0000-4000-8000-000000000001")
        var scope=try Workspace.scope(for:"same_workspace")
        let nonce=UUID().uuidString.lowercased()
        let sample=["state":"on","environment":"production","routeNonce":nonce]
        var replies=[[String:String]](),payloads=[[String:Any]]()
        if let url=ProcessInfo.processInfo.environment["MAGS_TEST_ALERT_WIRE"] {
            let rows=try JSONSerialization.jsonObject(with:Data(contentsOf:URL(fileURLWithPath:url))) as! [[String:Any]]
            precondition(rows.count==2)
            for row in rows {
                var receipt=row["registration"] as! [String:Any]
                precondition(receipt.removeValue(forKey:"code") as? Int==200)
                replies.append(receipt as! [String:String])
                payloads.append(row["payload"] as! [String:Any])
            }
            scope=payloads[0]["scope"] as! String
            precondition(payloads[1]["scope"] as? String==scope)
        }else{
            for marker in ["a","b"] {
                let route=String(repeating:marker,count:64)
                var reply=sample
                reply["alertRoute"]=route
                replies.append(reply)
                payloads.append(["kind":"test","scope":scope,"alertRoute":route])
            }
        }
        func register(_ reply:[String:String],_ challenge:String) async throws -> String? {
            var transport=Transport(profile:profile,token:"offline-fixture") { req in
                let body=try JSONSerialization.jsonObject(with:req.httpBody!) as! [String:Any]
                precondition(body["routeNonce"] as? String==challenge && body["alertRoute"]==nil)
                precondition(body["op"] as? String=="register-production" && body["device"] as? String==device)
                precondition(body["token"] as? String==token && req.url!.path.hasSuffix("/notifications/"+scope))
                return (try JSONSerialization.data(withJSONObject:reply),HTTPURLResponse(url:req.url!,statusCode:200,httpVersion:nil,headerFields:nil)!)
            }
            transport.signedPushEnvironment="production"
            return try await transport.notificationRegistration(scope:scope,device:device,token:token,routeNonce:challenge)
        }
        func inbox(_ actor:String,_ profile:Profile,_ device:String,_ scope:String)->DeviceInbox {
            let filename=Data((profile.namespace+"|"+actor).utf8).digest+".json"
            let journal=Journal(file:URL(fileURLWithPath:"/offline/"+filename))
            return DeviceInbox(journal,scope,device:device)
        }
        func key(_ actor:String,_ profile:Profile,_ device:String,_ token:String)->String {
            AlertEnrollment.key(inbox:inbox(actor,profile,device,scope),token:token)
        }
        let suite="test.mags.removals."+UUID().uuidString
        let defaults=UserDefaults(suiteName:suite)!
        defer {defaults.removePersistentDomain(forName:suite)}
        let removals=AlertRemovalQueue(defaults)
        let firstInbox=inbox("one",profile,device,scope)
        let otherInbox=inbox("two",profile,device,scope)
        let nextWorkspace=inbox("one",profile,device,String(repeating:"f",count:40))
        let nextProject=inbox("one",try Profile.accountProject(UUID().uuidString.lowercased()),device,scope)
        let nextPhone=inbox("one",profile,UUID().uuidString.lowercased(),scope)
        defaults.set(true,forKey:"push.removePending")
        precondition(!removals.contains(firstInbox) && !removals.contains(otherInbox))
        removals.set(true,for:firstInbox)
        for foreign in [otherInbox,nextWorkspace,nextProject,nextPhone] {
            precondition(!removals.contains(foreign))
            removals.set(false,for:foreign)
        }
        let reopened=AlertRemovalQueue(UserDefaults(suiteName:suite)!)
        precondition(reopened.contains(firstInbox))
        reopened.set(true,for:otherInbox)
        reopened.set(false,for:firstInbox)
        precondition(!removals.contains(firstInbox) && removals.contains(otherInbox))
        reopened.set(false,for:otherInbox)
        precondition(!removals.contains(otherInbox))
        let initial=key("one",profile,device,token),other=key("two",profile,device,token)
        let epoch=AlertEnrollment.select(initial,previous:nil)
        let saved=try JSONEncoder().encode(epoch)
        precondition(!String(decoding:saved,as:UTF8.self).contains(token))
        let restored=try JSONDecoder().decode(AlertEnrollment.self,from:saved)
        precondition(AlertEnrollment.select(initial,previous:restored)==epoch)
        let rotated=key("one",profile,device,"cd"+token)
        let newPhone=key("one",profile,UUID().uuidString.lowercased(),token)
        let newProject=key("one",try Profile.accountProject(UUID().uuidString.lowercased()),device,token)
        let pins=[initial,other,rotated,newPhone,newProject]
        precondition(Set(pins).count==pins.count)
        for pin in pins.dropFirst(){
            let next=AlertEnrollment.select(pin,previous:epoch)
            precondition(next.nonce != epoch.nonce)
            precondition(AlertEnrollment.select(initial,previous:next).nonce != epoch.nonce)
        }
        let old=try await register(replies[0],replies[0]["routeNonce"]!)!
        let next=try await register(replies[1],replies[1]["routeNonce"]!)!
        precondition(old != next)
        let before=AlertBinding(fingerprint:initial,scope:scope,route:old)
        let after=AlertBinding(fingerprint:other,scope:scope,route:next)
        for action in ["","pickup","review","transfer","devices","workflow","history"] {
            let delayed=AlertDestination(payload:payloads[0],action:action)!
            let current=AlertDestination(payload:payloads[1],action:action)!
            precondition(before.accepts(delayed,current:initial,scope:scope))
            for pin in pins.dropFirst(){precondition(!before.accepts(delayed,current:pin,scope:scope))}
            precondition(!before.accepts(delayed,current:nil,scope:scope))
            precondition(!after.accepts(delayed,current:other,scope:scope))
            precondition(!after.accepts(current,current:other,scope:String(repeating:"d",count:40)))
            precondition(after.accepts(current,current:other,scope:scope))
        }
        let legacy=try await register(["state":"on","environment":"production"],nonce)
        precondition(legacy==nil)
        for marker in [nil,"",next.uppercased(),next+"\n","wrong"] as [String?] {
            var message=payloads[1]
            message["alertRoute"]=marker
            let link=AlertDestination(payload:message,action:"review")!
            precondition(!after.accepts(link,current:other,scope:scope))
        }
        for field in ["routeNonce","alertRoute","environment"] {
            var reply=replies[1]
            reply[field]="malformed"
            do {
                _=try await register(reply,replies[1]["routeNonce"]!)
                fatalError("Unverified registration was accepted")
            }catch Issue.invalid{}
        }
        print("PASS • F13 registration, cold restore, delayed taps, same-name accounts, project, installation, token, legacy and malformed receipts")
    }
}
