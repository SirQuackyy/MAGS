import Foundation

@main enum PhoneWorkflowContract {
    static func main() async throws {
        guard let file=ProcessInfo.processInfo.environment["MAGS_TEST_PHONE_SWIFT_WIRE"] else {
            fatalError("Supply the service's phone workflow fixture")
        }
        let fixture=try JSONSerialization.jsonObject(with:Data(contentsOf:URL(fileURLWithPath:file))) as! [String:Any]
        let prepare=fixture["prepare"] as! [String:String]
        let confirm=fixture["confirm"] as! [String:Any]
        let prepared=fixture["prepared"] as! [String:Any]
        let profile=try Profile.accountProject(fixture["project"] as! String)
        let route=DesktopControlIntent.Route(
            owner:"a5fc97e7-ad5b-4a81-b28b-0c6849b6a890",project:profile.projectID,
            phone:"34d2e2f2-a1a6-4cc3-8d58-59889f218354",scope:prepared["scope"] as! String,
            feed:prepared["feed"] as! String,session:prepare["session"]!
        )
        let brief=try PhoneWorkflowBrief(route:route,id:UUID(uuidString:prepare["intent"]!)!,prompt:confirm["prompt"] as! String)
        let receipt=try JSONSerialization.data(withJSONObject:fixture["confirmed"]!)
        let reservation=try JSONSerialization.data(withJSONObject:prepared)
        let cloudPath="/v1/projects/"+route.project+"/desktop-requests/"+route.scope+"/"+route.feed
        var api=Transport(profile:profile,token:"test-token")
        var calls=0
        var retryConfirmation=false
        api.send={request in
            precondition(request.httpMethod=="POST" && request.url?.path==cloudPath)
            calls += 1
            let data=try JSONSerialization.jsonObject(with:request.httpBody!) as! NSDictionary
            let isPrepare=data["op"] as? String=="prepare-phone-start-v1"
            precondition(data==(isPrepare ? prepare as NSDictionary : confirm as NSDictionary))
            if !isPrepare && !retryConfirmation {
                retryConfirmation=true
                throw URLError(.networkConnectionLost)
            }
            return (isPrepare ? reservation : receipt,
                    HTTPURLResponse(url:request.url!,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        let exact=try await api.preparePhoneWorkflow(brief)
        do {
            _=try await api.confirmPhoneWorkflow(brief,prepared:exact)
            fatalError("Expected ambiguous confirmation")
        } catch let error as URLError {
            precondition(error.code == .networkConnectionLost)
        }
        let confirmed=try await api.confirmPhoneWorkflow(brief,prepared:exact)
        precondition(confirmed.ticket==exact.ticket && calls==3)
        func rejects(_ validate:() throws ->Void) {
            do {try validate();fatalError("Unexpectedly accepted a different workflow")}
            catch {}
        }
        let other=try PhoneWorkflowBrief(route:route,id:UUID(uuidString:brief.intent)!,prompt:brief.prompt+"!")
        rejects { _=try exact.confirmBody(other) }
        rejects { _=try PhoneWorkflowBrief.Prepared.verify(receipt,brief:brief) }
        for key in ["ticket","generation","session","intent","scope","policy"] {
            var update=fixture["confirmed"] as! [String:Any]
            update.removeValue(forKey:key)
            rejects { _=try PhoneWorkflowBrief.Confirmed.verify(JSONSerialization.data(withJSONObject:update),prepared:exact) }
        }
        let folder=FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at:folder,withIntermediateDirectories:true)
        defer {try? FileManager.default.removeItem(at:folder)}
        let journal=Journal(file:folder.appendingPathComponent("project"))
        let store=PhoneWorkflowStore(journal:journal,owner:route.owner,project:route.project,
                                    scope:route.scope,feed:route.feed,phone:route.phone)
        let initial=PhoneWorkflowStart(brief:brief)
        try store.replace(nil,with:initial)
        let ready=PhoneWorkflowStart(brief:brief,prepared:exact)
        try store.replace(initial,with:ready)
        rejects { try store.replace(initial,with:initial) }
        let disk=try store.read()
        precondition(disk==ready)
        let settled=PhoneWorkflowStart(brief:brief,prepared:exact,confirmed:confirmed)
        try store.replace(disk,with:settled)
        let restored=try store.read()
        precondition(restored?.receipt?.state=="queued" && restored?.receipt?.id==confirmed.ticket)
        rejects { try store.replace(settled,with:PhoneWorkflowStart(brief:other,prepared:exact)) }
        if let statusFile=ProcessInfo.processInfo.environment["MAGS_TEST_PHONE_STATUS_WIRE"] {
            let statusFixture=try JSONSerialization.jsonObject(
                with:Data(contentsOf:URL(fileURLWithPath:statusFile))) as! [String:Any]
            let query=statusFixture["request"] as! [String:String]
            let response=statusFixture["response"] as! [String:Any]
            let statusProfile=try Profile.accountProject(statusFixture["project"] as! String)
            let originalRoute=DesktopControlIntent.Route(owner:route.owner,project:statusProfile.projectID,
              phone:route.phone,scope:response["scope"] as! String,feed:response["feed"] as! String,
              session:query["session"]!)
            let original=try PhoneWorkflowBrief(route:originalRoute,id:UUID(uuidString:query["intent"]!)!,
              prompt:statusFixture["prompt"] as! String)
            let statusPath="/v1/projects/"+originalRoute.project+"/desktop-requests/"+originalRoute.scope+"/"+originalRoute.feed
            var statusAPI=Transport(profile:statusProfile,token:"test-token")
            statusAPI.send={request in
                precondition(request.httpMethod=="POST" && request.url?.path==statusPath)
                let body=try JSONDecoder().decode([String:String].self,from:request.httpBody!)
                precondition(body==query)
                return (try JSONSerialization.data(withJSONObject:response),
                    HTTPURLResponse(url:request.url!,statusCode:200,httpVersion:nil,headerFields:nil)!)
            }
            let status=try await statusAPI.phoneWorkflowStatus(original)
            precondition(status.state == .registered && status.confirmed?.ticket==response["ticket"] as? String)
            precondition(status.idea==response["idea"] as? String)
            for key in ["idea","ticket","promptDigest","intent","feed","session"] {
                var wrong=response
                wrong[key]="other"
                rejects {
                    _=try PhoneWorkflowBrief.Status.verify(
                        JSONSerialization.data(withJSONObject:wrong),brief:original)
                }
            }
            var noEvidence=response
            for key in ["idea","ticket","policy","generation","deliverBy","confirmBy"] {
                noEvidence.removeValue(forKey:key)
            }
            noEvidence["state"]="unverified"
            let missing=try PhoneWorkflowBrief.Status.verify(
                JSONSerialization.data(withJSONObject:noEvidence),brief:original)
            precondition(missing.confirmed==nil && missing.prepared==nil && !missing.state.terminal)
            let statusJournal=Journal(file:folder.appendingPathComponent("restored-project"))
            let statusStore=PhoneWorkflowStore(journal:statusJournal,owner:originalRoute.owner,project:originalRoute.project,
                scope:originalRoute.scope,feed:originalRoute.feed,phone:originalRoute.phone)
            let acknowledged=PhoneWorkflowStart(brief:original,prepared:status.prepared,
                confirmed:status.confirmed,observed:status)
            try statusStore.replace(nil,with:acknowledged)
            let afterRestart=try statusStore.read()
            precondition(afterRestart?.observed?.state == .registered && afterRestart?.observed?.idea==status.idea)
            print("Registered cloud status survived journal reopen")

        }
        print("Phone workflow preparation, confirmation and exact retry passed")
    }
}
