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
        try await choices(raw,entry,proposal,host:host,space:space,profile:profile)
        staleReport()
        if CommandLine.arguments.count==2 {try await serviceWire(CommandLine.arguments[1])}
        for reason in ["rules","plugins","qa","queue"] {
            var blocked=integration
            blocked["stage"]="blocked";blocked["reason"]=reason
            let message="Restore the required test input on the owning desktop."
            blocked["validation"]=[message]
            let checks=try verify(blocked,stage:"blocked")
            precondition(checks.primaryAction=="repair-recheck" && !checks.showsRepairOptions)
            precondition(checks.diagnostic==message && !checks.missingConflictDetails)
            blocked["stage"]="interrupted";blocked["agent"]="desktop";blocked["validation"]=[]
            let prior=try verify(blocked,stage:"interrupted")
            precondition(!prior.showsRepairOptions && prior.primaryAction=="repair-recheck" && prior.diagnostic==prior.explanation)
        }
        precondition(empty.showsRepairOptions && empty.diagnostic==nil)
        precondition(!MergeCheck.Gate.integration.suggestion.contains("conflicting"))
        print("PASS non-file checks keep their diagnosis, offer recheck and suppress conflict actions")
        let edits=try verify(patch,stage:"review")
        precondition(edits.primaryAction=="review" && edits.approvalTitle=="Accept edits and recheck" && edits.draft?.rows.count==1)
        var hosted = patch
        hosted["reason"] = "hosted-checks"
        hosted["role"] = "integration"
        hosted["task"] = String(repeating:"1",count:40)
        hosted["choices"] = ["core"]
        hosted["qa"] = false
        var unityFile = entry
        unityFile["change"] = "modified"
        unityFile["local"] = unityFile["committed"]
        hosted["files"] = [unityFile]
        let unity = try verify(hosted, stage:"review")
        precondition(unity.hostedCheckRepair && unity.primaryAction=="review" && unity.showsRepairOptions)
        precondition(unity.approvalDetail.contains("fresh Unity checks"))
        hosted["stage"] = "inspected"
        hosted["agent"] = ""
        hosted["draft"] = nil
        let inspectedUnity = try verify(hosted, stage:"inspected")
        precondition(inspectedUnity.primaryAction=="repair-plan")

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

extension RecoveryContract {
    static func choices(_ raw:[String:Any],_ entry:[String:Any],_ draft:[String:Any],
                        host:DesktopDevice,space:Workspace,profile:Profile)async throws {
        let idea=raw["id"] as! String
        func checked(_ value:[String:Any])throws->RepairDetail {
            let data=try JSONSerialization.data(withJSONObject:value)
            return try RepairOffer(id:idea,digest:data.digest,stage:value["stage"] as! String).verified(data)
        }
        var image=entry;image["path"]="Assets/Icon.png"
        var text=entry;text["local"]=nil
        var inspection=raw
        inspection["stage"]="inspected";inspection["agent"]="";inspection["composer"]=true
        inspection["choices"]=[];inspection["files"]=[image,text];inspection["sideSelection"]=true;inspection["wholeFiles"]=[0]
        let detail=try checked(inspection)
        precondition(detail.canChooseSides && detail.primaryAction=="choose")
        precondition(detail.wholeFile(0) && !detail.wholeFile(1) && detail.files[1].sideLabel(local:true).contains("Delete file"))
        precondition(detail.selection([1:"L",0:"T"])=="TL" && detail.selection([0:"T"])==nil && detail.selection([1:"X",0:"L"])==nil)
        for bad in ["","L","LLL","lt","LL\n","LR","LT "] {precondition(!detail.canSubmit(bad))}
        for indices in [[1],[0,0],[-1],[2]] {
            var invalid=inspection;invalid["wholeFiles"]=indices
            precondition((try? checked(invalid))==nil)
        }
        for (key,value) in [("stage","manual" as Any),("agent","desktop" as Any),("files",[] as Any),("batch",["tasks":[["x"]]] as Any)] {
            var invalid=inspection;invalid[key]=value
            precondition((try? checked(invalid))==nil)
        }
        var old=inspection;old["sideSelection"]=nil;old["wholeFiles"]=nil
        let legacy=try checked(old)
        precondition(!legacy.canChooseSides && !legacy.canSubmit("LT"))
        var reviewed=raw,proposal=draft
        reviewed["files"]=[image];reviewed["wholeFiles"]=[0];reviewed["composer"]=true;reviewed["agent"]="patch"
        proposal["userSelection"]=true;reviewed["draft"]=proposal
        precondition((try? checked(reviewed))==nil)
        proposal["rows"]=[["index":0,"choice":"local","why":"Keep the local image","diff":"","result":image["local"]!] as [String:Any]]
        reviewed["draft"]=proposal
        let verified=try checked(reviewed)
        precondition(verified.primaryAction=="review" && verified.draft?.userSelection==true && verified.approvalTitle.contains("choices"))
        let bytes=try JSONSerialization.data(withJSONObject:inspection)
        let offer=RepairOffer(id:idea,digest:bytes.digest,stage:"inspected")
        var owner=host;owner.repairs=[offer]
        let ticket=UUID()
        var reads=0,writes=0
        let client=Transport(profile:profile,token:"offline"){ req in
            let url=req.url!
            let data:Data
            if req.httpMethod=="GET" {
                reads+=1
                precondition(url.path.hasSuffix("/objects/"+space.scope+"/"+bytes.digest))
                data=bytes
            } else {
                writes+=1
                let payload=try JSONDecoder().decode([String:String].self,from:req.httpBody!)
                precondition(payload==["op":"repair-choose","id":ticket.uuidString.lowercased(),"idea":idea,"session":host.session!,"digest":bytes.digest,"prompt":"TL"])
                precondition(url.path.hasSuffix("/desktop-requests/"+space.scope+"/"+host.feed))
                data=try JSONEncoder().encode(["id":ticket.uuidString.lowercased(),"op":"repair-choose","state":"queued"])
            }
            return (data,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        let answer=try await client.requestRepair("repair-choose",offer:offer,owner:owner,target:owner,in:space,ticket:ticket,feedback:"TL")
        precondition(answer.state=="queued" && reads==1 && writes==1)
        for prompt in ["T","LLT","x","LL\n"] {
            do {_=try await client.requestRepair("repair-choose",offer:offer,owner:owner,target:owner,in:space,ticket:ticket,feedback:prompt);fatalError()} catch {}
        }
        var replacement=DesktopDevice(reviewVersion:2,tool:nil,feed:host.feed,label:"Fixture",session:UUID().uuidString.lowercased(),online:true,age:0,last:nil)
        replacement.repairs=[offer]
        do {_=try await client.requestRepair("repair-choose",offer:offer,owner:owner,target:replacement,in:space,ticket:ticket,feedback:"TL");fatalError()} catch {}
        do {_=try await client.requestRepair("repair-apply",offer:offer,owner:owner,target:owner,in:space,ticket:ticket);fatalError()} catch {}
        precondition(writes==1)
        print("PASS explicit whole-file choices, deletion labels, version capability, exact draft payload and separate approval")
    }

    static func staleReport() {
        let base=String(repeating:"1",count:40),head=String(repeating:"2",count:40)
        let review=MacMerge.Detail(id:"idea",title:"Test",source:"studio/idea/integration",branch:"main",base:base,head:head,checked:100,tasks:1,qa:[],checks:nil,files:[])
        let rows=[MergeCheck(gate:.tasks,state:.blocked,count:1),MergeCheck(gate:.revisions,state:.blocked,count:1)]
        let stale=MergeSnapshot(id:"idea",state:.stale,checked:100,base:base,head:head,rows:rows,restriction:nil)
        precondition(stale.firstBlock?.gate == .revisions && stale.reviewIssue != nil && stale.conflicts(with:review,captured:120))
        let noPin=MergeSnapshot(id:"idea",state:.blocked,checked:nil,base:nil,head:nil,rows:rows,restriction:nil)
        precondition(noPin.valid(at:120) && noPin.reviewIssue != nil && noPin.conflicts(with:review,captured:101))
        precondition(!noPin.conflicts(with:review,captured:90))
        let malformed=MergeSnapshot(id:"idea",state:.stale,checked:nil,base:nil,head:nil,rows:rows,restriction:nil)
        precondition(!malformed.valid(at:120))
        print("PASS stale and unverified revisions block old offers without vetoing a newer verified replacement")
    }

    // Optional offline artifact produced by integration/merge-wire.mjs from
    // the Rust desktop_merge_wire test. No network or live account is used.
    static func serviceWire(_ path:String)async throws {
        let fixture=try Data(contentsOf:URL(fileURLWithPath:path))
        guard let bundle=try JSONSerialization.jsonObject(with:fixture) as? [String:Any],
              bundle["schema"] as? Int==1,let cases=bundle["cases"] as? [[String:Any]],
              cases.count==3,Set(cases.compactMap{$0["name"] as? String})==["stale","binary","qa"] else{throw Issue.invalid}
        let profile=try Profile.accountProject(UUID().uuidString.lowercased())
        for item in cases {
            guard let name=item["name"] as? String,let workflow=item["workflow"] as? String,let feed=item["feed"] as? String,
                  let scope=item["scope"] as? String,let raw=item["report"] as? String,
                  let page=item["devices"] as? [String:Any],let objects=item["objects"] as? [String:String] else{throw Issue.invalid}
            let bytes=Data(raw.utf8)
            let record=try DesktopReport.decode(bytes,feed:feed)
            guard let check=record.reports.project?.mergeChecks?.first(where:{$0.id==workflow}) else{throw Issue.invalid}
            let base=Workspace(scope:scope,head:.init(revision:1,digest:bytes.digest),manifest:.init(v:1,revision:1,parent:"",files:[]))
            let client=Transport(profile:profile,token:"offline"){ req in
                let url=req.url!
                let reply:Data
                if req.httpMethod=="POST" {
                    let body=try JSONDecoder().decode([String:String].self,from:req.httpBody!)
                    precondition(body["op"]=="devices" && body["repairChoices"]=="v1" && body["repairs"]=="v1")
                    reply=try JSONSerialization.data(withJSONObject:page)
                } else {
                    guard let body=objects[url.lastPathComponent] else{throw Issue.invalid}
                    reply=Data(body.utf8)
                }
                return (reply,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
            }
            let devices=try await client.desktops(in:base)
            guard let owner=devices.first(where:{$0.feed==feed}),owner.online,owner.merges?.items.isEmpty != false else{throw Issue.invalid}
            var repair:RepairDetail?
            for offer in owner.repairs ?? [] {
                let detail=try offer.verified(await client.object(scope,offer.digest))
                if offer.id==workflow {repair=detail}
            }
            switch name {
            case "stale":
                precondition(check.state == .stale && check.checked != nil && check.base != nil && check.head != nil)
                precondition(check.firstBlock?.gate == .revisions && check.reviewIssue != nil)
            case "binary":
                precondition(check.state == .blocked && check.firstBlock?.gate == .conflicts)
                precondition(repair?.canChooseSides==true && repair?.wholeFiles==[0] && repair?.selection([0:"L"])=="L")
            case "qa":
                guard let repair else{throw Issue.invalid}
                precondition(check.state == .blocked && repair.files.isEmpty && repair.diagnostic?.hasPrefix("A required test fixture is missing")==true)
                precondition(repair.primaryAction=="repair-recheck" && !repair.showsRepairOptions && !repair.missingConflictDetails)
                precondition(check.firstBlock?.gate.suggestion.contains("conflicting") != true)
            default:throw Issue.invalid
            }
            print("PASS Rust desktop → service → Swift merge case",name)
        }
    }
}
