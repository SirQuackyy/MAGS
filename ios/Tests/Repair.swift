import Foundation

@main struct RecoveryContract {
    static func main() async throws {
        let idea="idea-4",feed=UUID().uuidString.lowercased(),session=UUID().uuidString.lowercased()
        let entry:[String:Any]=["path":"Assets/Crew.cs","local":String(repeating:"1",count:40),"committed":String(repeating:"2",count:40),"change":"conflict"]
        let raw:[String:Any]=["id":idea,"stage":"review","binding":String(repeating:"a",count:64),"snapshot":String(repeating:"b",count:64),
                "at":2000,"files":[entry],"reason":"conflict","role":"unity-systems","agent":"resolve","task":"move","choices":["task"],"qa":true,"advice":["qa"]]
        let bytes=try JSONSerialization.data(withJSONObject:raw)
        let offer=RepairOffer(id:idea,digest:bytes.digest,stage:"review")
        let record=try offer.verified(bytes)
        precondition(record.files.count==1 && record.choices==["task"] && record.qa)
        precondition((try? offer.verified(bytes+Data([0])))==nil)
        var bad=raw;bad["choices"]=["anything-else"]
        let unknown=try JSONSerialization.data(withJSONObject:bad)
        precondition((try? RepairOffer(id:idea,digest:unknown.digest,stage:"review").verified(unknown))==nil)
        var host=DesktopDevice(reviewVersion:2,tool:nil,feed:feed,label:"Fixture",session:session,online:true,age:1,last:nil)
        host.repairs=[offer]
        let scope=String(repeating:"d",count:40)
        let space=Workspace(scope:scope,head:Pointer(revision:2,digest:bytes.digest),manifest:Manifest(v:1,revision:2,parent:"",files:[]))
        let profile=try Profile(api:"https://mags-test.example.workers.dev",origin:"https://test.auth.us-east-1.amazoncognito.com",clientId:"abcde123",commit:scope).checked()
        let ticket=UUID()
        let api=Transport(profile:profile,token:"offline",send:{ req in
            guard let url=req.url,let data=req.httpBody else{throw Issue.invalid}
            let payload=try JSONDecoder().decode([String:String].self,from:data)
            precondition(payload==["op":"repair-apply","session":session,"id":ticket.uuidString.lowercased(),"idea":idea,"digest":bytes.digest])
            let response=try JSONSerialization.data(withJSONObject:["op":"repair-apply","id":ticket.uuidString.lowercased(),"state":"queued"])
            return (response,HTTPURLResponse(url:url,statusCode:201,httpVersion:nil,headerFields:nil)!)
        })
        let receipt=try await api.requestRepair("repair-apply",offer:offer,owner:host,target:host,in:space,ticket:ticket)
        precondition(receipt.state=="queued")
        let blocked=Transport(profile:profile,token:"offline",send:{ _ in fatalError("A refused request escaped") })
        var restarted=DesktopDevice(reviewVersion:2,tool:nil,feed:feed,label:"Fixture",
            session:UUID().uuidString.lowercased(),online:true,age:1,last:nil)
        restarted.repairs=[offer]
        var duplicate=host;duplicate.repairs=[offer,offer]
        for dest in [restarted,duplicate] {
            do{_=try await blocked.requestRepair("repair-apply",offer:offer,owner:host,target:dest,in:space,ticket:ticket);fatalError()}
            catch Issue.stale {}
        }
        do{_=try await blocked.requestRepair("repair-apply",offer:offer,owner:host,target:host,in:space,ticket:ticket){false};fatalError()}
        catch Issue.stale {}
        do{_=try await blocked.requestRepair("repair-apply",offer:offer,owner:host,target:host,in:space,ticket:ticket,feedback:"invalid"){
            fatalError("Invalid feedback reserved a ticket")
        };fatalError()}catch Issue.invalid {}
        print("PASS refusal before transport on changed desktop, duplicate offer, lost authority or invalid payload")
        host.repairs=[]
        do { _=try await api.requestRepair("repair-apply",offer:offer,owner:host,target:host,in:space,ticket:ticket);fatalError() }
        catch Issue.stale {}
        let draft=try record.consultation(in:space,profile:profile)
        precondition(profile.permits(draft))
        let feedback="Keep existing movement. Why change input?"
        let thread=Transport(profile:profile,token:"offline",send:{req in
            let payload=try JSONDecoder().decode([String:String].self,from:req.httpBody!)
            precondition(payload["op"]=="repair-plan" && payload["prompt"]==feedback && payload["digest"]==offer.digest)
            let data=try JSONSerialization.data(withJSONObject:["op":"repair-plan","id":ticket.uuidString.lowercased(),"state":"queued"])
            return (data,HTTPURLResponse(url:req.url!,statusCode:201,httpVersion:nil,headerFields:nil)!)
        })
        host.repairs=[offer]
        _=try await thread.requestRepair("repair-plan",offer:offer,owner:host,target:host,in:space,ticket:ticket,feedback:feedback)
        do{_=try await thread.requestRepair("repair-apply",offer:offer,owner:host,target:host,in:space,ticket:ticket,feedback:feedback);fatalError()}catch Issue.invalid{}
        var patch=raw
        patch["agent"]="patch";patch["composer"]=true
        var proposal:[String:Any]=["parent":String(repeating:"1",count:40),"incoming":String(repeating:"2",count:40),
            "summary":"Combined","question":"","dialogue":["You · Keep both"],"payload":String(repeating:"3",count:64),
            "rows":[["index":0,"choice":"combined","why":"Keep input","diff":"@@ -1 +1 @@\n-a\n+b","result":String(repeating:"4",count:40)] as [String:Any]]]
        func verify(_ value:[String:Any],stage:String)throws->RepairDetail {
            let data=try JSONSerialization.data(withJSONObject:value)
            return try RepairOffer(id:idea,digest:data.digest,stage:stage).verified(data)
        }
        patch["draft"]=proposal
        var integration=patch
        integration["role"]="integration";integration["task"]="qa-telemetry"
        let ready=try verify(integration,stage:"review")
        precondition(ready.integrationConflict && ready.approvalDetail.contains("integration branch"))
        integration["stage"]="inspected";integration["agent"]="";integration["draft"]=nil;integration["choices"]=[String]()
        let files=try verify(integration,stage:"inspected")
        precondition(files.primaryAction=="repair-plan" && files.files.count==1)
        integration["files"]=[];integration["role"]="";integration["task"]=""
        let empty=try verify(integration,stage:"inspected")
        precondition(empty.missingConflictDetails && empty.primaryAction=="repair-inspect")
        print("PASS final role conflict, review scope and stale empty inspection recovery")
        let edits=try verify(patch,stage:"review")
        precondition(edits.primaryAction=="review" && edits.approvalTitle=="Accept edits and recheck" && edits.draft?.rows.count==1)
        proposal["rows"]=[];patch["draft"]=proposal
        precondition((try? verify(patch,stage:"review"))==nil)
        proposal["question"]="Keep both?";proposal["payload"]=""
        patch["draft"]=proposal;patch["agent"]="question";patch["stage"]="manual"
        let question=try verify(patch,stage:"manual")
        precondition(question.primaryAction=="answer")
        patch["stage"]="review"
        precondition((try? verify(patch,stage:"review"))==nil)
        print("PASS reviewable agent edits, follow-up questions, incomplete drafts and feedback scope")
        print("PASS verified comparison, changed bytes, invalid choices, scoped apply, expired offer, cloud review draft")
    }
}
