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
        host.repairs=[]
        do { _=try await api.requestRepair("repair-apply",offer:offer,owner:host,target:host,in:space,ticket:ticket);fatalError() }
        catch Issue.stale {}
        let draft=try record.consultation(in:space,profile:profile)
        precondition(profile.permits(draft))
        print("PASS verified comparison, changed bytes, invalid choices, scoped apply, expired offer, cloud review draft")
    }
}
