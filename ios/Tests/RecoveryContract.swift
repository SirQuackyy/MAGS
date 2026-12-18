import Foundation

@main struct TestJobRecovery {
    @MainActor static func main() async throws {
        let uuid={ UUID().uuidString.lowercased() }
        let account=uuid(),project=uuid(),job=uuid(),desk=uuid(),deskB=uuid()
        let data:[String:Any]=["accountId":account,"devices":[
            ["id":desk,"localProject":project,"name":"Desk"],
            ["id":deskB,"localProject":project,"name":"Desk"],
            ["id":uuid(),"localProject":uuid(),"name":"Other project"],
            ["id":uuid(),"name":"Phone"]
        ]]
        let inventory:JobRecovery.Inventory=try JobRecovery.decode(data)
        let targets=try inventory.eligible(owner:account,project:project)
        precondition(targets.count==2 && targets[0].label != targets[1].label)
        precondition((try? inventory.eligible(owner:uuid(),project:project))==nil)
        let target=targets.first{$0.id==deskB}!
        let original:[String:Any]=["jobId":job,"projectId":project,"mode":"local","kind":"codex",
            "device":desk,"status":"WAITING","waitReason":"offer-timeout","generation":1]
        let row:JobRecovery.Record=try JobRecovery.decode(original)
        precondition(row.canOffer)
        for failure in ["compile","tests","evidence","interrupted","execution"] {
            let problem:JobRecovery.Record=try JobRecovery.decode(original.merging([
                "kind":"companion-native","status":"FAILED","providerFailure":"unity-"+failure
            ]){_,v in v})
            precondition(!problem.guidance.isEmpty && !problem.canOffer)
        }
        let live:JobRecovery.Record=try JobRecovery.decode(original.merging([
            "kind":"companion-native","status":"RUNNING","editorState":"running"
        ]){_,v in v})
        precondition(live.title=="Unity checks in progress")
        var count=0
        let sparse=try await JobRecovery.read(project:project,attention:true,cursor:nil){path,body in
            count+=1
            precondition(path=="jobs/page" && body?["needsAttention"] as? Bool==true)
            return ["jobs":[],"next":"cursor"+String(count)]
        }
        precondition(count==4 && sparse.next=="cursor4")
        let page=try await JobRecovery.read(project:project,attention:true,cursor:sparse.next){_,body in
            precondition(body?["cursor"] as? String=="cursor4")
            return ["jobs":[original]]
        }
        precondition(page.jobs==[row] && page.next==nil)
        let foreign=original.merging(["projectId":uuid()]){_,n in n}
        var paths=[String]()
        let legacy=try await JobRecovery.read(project:project,attention:true,cursor:nil,owner:account){path,body in
            paths.append(path)
            if path=="jobs/page" {throw Issue.server(400)}
            precondition(body==nil)
            return ["jobs":[original]]
        }
        precondition(legacy.legacy && legacy.jobs.count==1 && paths==["jobs/page","jobs"])
        for (code,cursor) in [(403,nil as String?),(500,nil),(404,"next")] {
            let denied=try? await JobRecovery.read(project:project,attention:true,cursor:cursor){path,_ in
                precondition(path=="jobs/page")
                throw Issue.server(code)
            }
            precondition(denied==nil)
        }
        for bad in [[foreign],[original,original],[original.merging(["accountId":uuid()]){_,new in new}]] {
            let wrong=try? await JobRecovery.read(project:project,attention:false,cursor:nil,owner:account){path,_ in
                if path=="jobs/page" {throw Issue.server(405)}
                return ["jobs":bad]
            }
            precondition(wrong==nil)
        }
        let current=try await JobRecovery.read(project:project,attention:false,cursor:nil){_,_ in
            ["jobs":[original],"legacy":true]
        }
        precondition(!current.legacy)
        let epoch=UUID()
        var statusPass=JobRecovery.Scan(project:project,owner:account,attention:true,epoch:epoch,depth:1)
        let checked=try statusPass.accept(legacy,prior:[],project:project,owner:account,attention:true,epoch:epoch)
        precondition(checked?.legacy==true)

        let wrong=try? await JobRecovery.read(project:project,attention:true,cursor:nil){_,_ in ["jobs":[foreign]]}
        precondition(wrong==nil)
        for takeover in [false,true] {
            var saved=original,posted=0
            let result=try? await JobRecovery.change(row,to:.offer(target)){path,body in
                if path=="jobs/"+job+"/status" {precondition(body==nil);return saved}
                precondition(path=="jobs/"+job+"/offer" && body?["generation"] as? Int==1 && body?["device"] as? String==deskB)
                posted+=1
                saved["generation"]=2
                saved["status"]="LOCAL"
                saved["device"]=takeover ? desk:deskB
                throw URLError(.timedOut)
            }
            precondition((result==nil)==takeover && posted==1)
        }
        var stale=original
        stale["generation"]=2
        let refused=try? await JobRecovery.change(row,to:.offer(target)){_,body in precondition(body==nil);return stale}
        precondition(refused==nil)
        var flags=original
        flags["status"]="EXPIRED"
        flags["mode"]="cloud"
        flags["cleanupState"]="NEEDS_REPAIR"
        flags["effectState"]="UNCERTAIN"
        flags["outboxState"]="NEEDS_REPAIR"
        flags["repairScopes"]=["job","outbox"]
        let uncertain:JobRecovery.Record=try JobRecovery.decode(flags)
        precondition(uncertain.uncertain && !uncertain.canOffer && uncertain.safeRepairs==[.job])
        let repaired=try await JobRecovery.change(uncertain,to:.repair(.job)){path,body in
            if let body {
                precondition(path=="jobs/"+job+"/repair" && body["scope"] as? String=="job")
                flags["cleanupState"]="RETRYING";flags["repairScopes"]=[]
                return ["scheduled":true,"scope":"job"]
            }
            return flags
        }
        precondition(repaired.uncertain && repaired.safeRepairs.isEmpty)
        flags["effectState"]=nil
        flags["status"]="QUEUED"
        flags["repairScopes"]=["outbox"]
        let pending:JobRecovery.Record=try JobRecovery.decode(flags)
        precondition(pending.safeRepairs==[.outbox] && !pending.canOffer)
        try await passiveRefresh(account,project,original)
        try await recoveryIssues(account,project,job)
        try await editorRecovery(project,job,target)
        try await desktopPickup(project,job,desk,target)
        if CommandLine.arguments.count==2 {
            if CommandLine.arguments[1]=="--pickup-wire" {try await pickupWire()}
            else {try await wire(CommandLine.arguments[1])}
        }
        print("Account recovery passed for scoped pagination, consent routing, lost replies, competing owners and quarantined effects")
    }
}

extension TestJobRecovery {
    typealias JSON=[String:Any]
    @MainActor static func recoveryIssues(_ account:String,_ project:String,_ job:String) async throws {
        let effect:JSON=["scope":"effect","state":"BLOCKED","reason":"uncertain-charge","action":"review-provider",
                         "attempts":0,"updatedAt":1_900_000_000]
        let cleanup:JSON=["scope":"job","state":"NEEDS_REPAIR","reason":"throttled","action":"retry-cleanup",
                          "attempts":6,"updatedAt":1_900_000_000]
        let outbox:JSON=["scope":"outbox","state":"NEEDS_REPAIR","reason":"delivery-failed",
                         "action":"retry-delivery","attempts":6]
        let pending:JSON=["scope":"effect","state":"CHECKING","reason":"awaiting-receipt","action":"wait",
                          "attempts":2,"nextCheck":1_900_000_070,"updatedAt":1_900_000_000]
        let original:JSON=["jobId":job,"projectId":project,"kind":"codex","mode":"api","status":"EXPIRED",
                           "generation":3,"cleanupState":"NEEDS_REPAIR","cleanupReason":"throttled",
                           "repairScopes":["job"],"recoveryIssues":[cleanup,pending]]
        let status="jobs/"+job+"/status",repair="jobs/"+job+"/repair"
        func record(_ fields:JSON)throws->JobRecovery.Record {try JobRecovery.decode(fields)}
        let row=try record(original)
        precondition(row.safeRepairs==[.job] && row.issues.count==2 && !row.canOffer)
        let detail=row.issues[1]
        precondition(detail.safeMetadata && detail.attempts==2 && detail.nextCheck==1_900_000_070 && detail.updatedAt==1_900_000_000)
        precondition(!detail.explanation.isEmpty && !detail.nextStep.isEmpty)
        var blocked=original
        blocked["recoveryIssues"]=[effect]
        blocked["repairScopes"]=[]
        blocked["cleanupState"]=nil
        let uncertain=try record(blocked)
        precondition(uncertain.uncertain && uncertain.safeRepairs.isEmpty && !uncertain.canOffer)
        var checked=0
        let readOnly=try await JobRecovery.status(uncertain,project:project,owner:account){path,body in
            checked+=1
            precondition(path==status && body==nil)
            return blocked
        }
        precondition(checked==1 && readOnly.uncertain)
        var delivery=original
        delivery["status"]="QUEUED"
        delivery["outboxState"]="NEEDS_REPAIR"
        delivery["cleanupState"]=nil
        delivery["cleanupReason"]=nil
        delivery["repairScopes"]=["outbox"]
        delivery["recoveryIssues"]=[outbox]
        let canDeliver=try record(delivery)
        precondition(canDeliver.safeRepairs==[.outbox])
        delivery["recoveryIssues"]=[outbox,effect]
        let quarantined=try record(delivery)
        precondition(quarantined.uncertain && quarantined.safeRepairs.isEmpty)
        var attempts=0
        for unsafe in [quarantined,uncertain] {
            for scope in [JobRecovery.Repair.job,.outbox] {
                let result=try? await JobRecovery.perform(unsafe,to:.repair(scope),project:project,owner:account){_,_ in
                    attempts+=1;return [:]
                }
                precondition(result==nil && attempts==0)
            }
        }
        for patch:JSON in [["action":"retry-delivery"],["action":"unknown-secret"],["state":"RETRYING"],
                           ["scope":"external-secret"],["attempts":-1],["updatedAt":-1],["reason":"secret-provider-exception"]] {
            let issue=cleanup.merging(patch){_,n in n}
            var invalid=original
            invalid["recoveryIssues"]=[issue]
            let unsafe=try record(invalid)
            precondition(!unsafe.verifiedActions && !unsafe.canOffer && unsafe.safeRepairs.isEmpty)
            let info=unsafe.issues[0]
            precondition(!(info.explanation+info.nextStep+info.title).contains("secret"))
        }
        for patch:JSON in [["repairScopes":[]],["repairScopes":["job","effect"]],["repairScopes":["job","job"]],
                            ["recoveryIssues":[pending]],["recoveryIssues":[cleanup,cleanup]],["status":"RUNNING"],
                            ["mode":"local"],["cleanupState":"RETRYING"],["cleanupReason":"unexpected-definition"]] {
            let unsafe=try record(original.merging(patch){_,n in n})
            precondition(unsafe.safeRepairs.isEmpty)
        }
        for patch:JSON in [["projectId":UUID().uuidString.lowercased()],["jobId":UUID().uuidString.lowercased()],
                           ["accountId":UUID().uuidString.lowercased()],["generation":2],["mode":"local"],["kind":"speech"]] {
            let invalid=try? await JobRecovery.status(row,project:project,owner:account){path,body in
                precondition(path==status && body==nil)
                return original.merging(patch){_,n in n}
            }
            precondition(invalid==nil)
        }
        let wrong=try? await JobRecovery.status(row,project:UUID().uuidString.lowercased(),owner:account){_,_ in
            preconditionFailure("wrong project reached transport")
        }
        precondition(wrong==nil)
        var changed=original
        changed["recoveryIssues"]=[cleanup.merging(["attempts":7]){_,n in n},pending]
        let observed=try await JobRecovery.perform(row,to:.repair(.job),project:project,owner:account){path,body in
            precondition(path==status && body==nil)
            return changed
        }
        precondition(observed.outcome == .changed)
        var after=original
        after["repairScopes"]=[]
        after["cleanupState"]="RETRYING"
        after["recoveryIssues"]=[cleanup.merging(["action":"wait","state":"RETRYING","nextCheck":1_900_000_001]){_,n in n},pending]
        let valid:JSON=["scheduled":true,"scope":"job","generation":3,"jobId":job,"projectId":project]
        let bad:[JSON]=[["scheduled":false],["scope":"effect"],["scope":"outbox"],["generation":4],["generation":NSNull()],
                        ["jobId":UUID().uuidString.lowercased()],["projectId":UUID().uuidString.lowercased()],
                        ["accountId":UUID().uuidString.lowercased()],["scheduled":1]]
        for patch in bad+[[:]] {
            var calls=[String]()
            let result=try await JobRecovery.perform(row,to:.repair(.job),project:project,owner:account){path,body in
                calls.append(path)
                if body != nil {
                    precondition(path==repair && body?["generation"] as? Int==3 && body?["scope"] as? String=="job")
                    return valid.merging(patch){_,n in n}
                }
                return calls.count==1 ? original:after
            }
            precondition(calls==[status,repair,status] && (result.outcome == .scheduled)==patch.isEmpty)
        }
        for advanced in [false,true] {
            var calls=[String]()
            let result=try await JobRecovery.perform(row,to:.repair(.job),project:project,owner:account){path,body in
                calls.append(path)
                if body != nil {
                    if advanced {return valid}
                    throw URLError(.timedOut)
                }
                if calls.count==1 {return original}
                return advanced ? after.merging(["generation":4]){_,n in n}:after
            }
            precondition(calls==[status,repair,status] && result.outcome == .unconfirmed)
        }
        var interrupted=0
        let stale=try? await JobRecovery.perform(row,to:.repair(.job),project:project,owner:account){_,body in
            interrupted+=1
            if body != nil {throw Issue.account}
            return original
        }
        precondition(stale==nil && interrupted==2)
        print("Read-only charge checks, compatible issues, action gating, fresh preflight, scoped acknowledgements and no replay passed")
    }
}

extension TestJobRecovery {
    @MainActor static func wire(_ path:String) async throws {
        let data=try Data(contentsOf:URL(fileURLWithPath:path))
        let fixture=try JSONSerialization.jsonObject(with:data) as! JSON
        let project=fixture["projectId"] as! String
        let ids=fixture["ids"] as! [String:String]
        let byID=fixture["statusById"] as! [String:JSON]
        var jobs=[JobRecovery.Record]()
        for attention in [false,true] {
            let pages=fixture[attention ? "attentionPages":"pages"] as! [JSON]
            var index=0,cursor:String?
            var records=[JobRecovery.Record]()
            repeat {
                let page=try await JobRecovery.read(project:project,attention:attention,cursor:cursor){path,body in
                    precondition(path=="jobs/page" && body?["needsAttention"] as? Bool==attention && index<pages.count)
                    if index>0 {precondition(body?["cursor"] as? String==pages[index-1]["next"] as? String)}
                    defer {index+=1}
                    return pages[index]
                }
                records.append(contentsOf:page.jobs)
                cursor=page.next
            }while cursor != nil
            precondition(index==pages.count && Set(records.map(\.id)).count==records.count)
            if attention {
                precondition(!records.contains{$0.id==ids["healthy"]})
            } else {jobs=records}
        }
        precondition(Set(jobs.map(\.id))==Set(ids.values))
        for row in jobs {
            let fresh=try await JobRecovery.status(row,project:project){path,body in
                precondition(path=="jobs/"+row.id+"/status" && body==nil)
                return byID[row.id]!
            }
            precondition(fresh.verifiedActions)
            if row.id==ids["uncertain"] {precondition(fresh.uncertain && fresh.safeRepairs.isEmpty)}
            if row.id==ids["checking"] {precondition(!fresh.issues.isEmpty && fresh.safeRepairs.isEmpty)}
        }
        for repair in fixture["repairs"] as! [JSON] {
            let row:JobRecovery.Record=try JobRecovery.decode(repair["before"] as! JSON)
            let expected=repair["request"] as! JSON
            let scope=JobRecovery.Repair(rawValue:expected["scope"] as! String)!
            precondition(row.safeRepairs==[scope])
            var calls=0
            let result=try await JobRecovery.perform(row,to:.repair(scope),project:project){path,body in
                calls+=1
                if let body {
                    precondition(calls==2 && path=="jobs/"+row.id+"/repair" && NSDictionary(dictionary:body).isEqual(to:expected))
                    return repair["ack"] as! JSON
                }
                precondition(path=="jobs/"+row.id+"/status")
                return repair[calls==1 ? "before":"after"] as! JSON
            }
            precondition(calls==3 && result.outcome == .scheduled && result.row.safeRepairs.isEmpty)
        }
        print("Local service fixtures passed for all pages, attention pages, job status and both scoped repair acknowledgements")
    }
}


extension TestJobRecovery {
    @MainActor static func editorRecovery(_ project:String,_ job:String,_ target:JobRecovery.Target) async throws {
        let original:JSON=["projectId":project,"jobId":job,"kind":"companion-native","mode":"cloud",
                           "status":"EXPIRED","generation":1,"editorState":"running",
                           "editorRecovery":"PENDING","editorRecoveryAttempts":3,
                           "editorRecoveryAt":1_900_000_000,"dueAt":1_900_000_045,
                           "cleanupState":"NEEDS_REPAIR","repairScopes":["job"]]
        let status="jobs/"+job+"/status"
        func row(_ fields:JSON)throws->JobRecovery.Record {try JobRecovery.decode(fields)}
        let expected=[
            "awaiting-expiry":"original reservation", "live":"recently reported progress",
            "awaiting-result":"accepted the work", "interrupted":"stopped reporting",
            "legacy-unverified":"older Editor", "invalid-evidence":"saved Unity records",
            "transfer-unavailable":"could not reach", "not-assigned":"No Unity Editor"
        ]
        let pending=try row(original)
        precondition(pending.editorPending && pending.title=="Worker expired · Checking Unity result")
        precondition(pending.guidance.contains("original Unity run"))
        for (reason,phrase) in expected {
            let fields=original.merging(["editorRecoveryReason":reason]){_,new in new}
            let page=try await JobRecovery.read(project:project,attention:true,cursor:nil){path,body in
                precondition(path=="jobs/page" && body?["needsAttention"] as? Bool==true)
                return ["jobs":[fields]]
            }
            let item=page.jobs[0]
            precondition(item.editorRecoveryReason==reason && item.editorRecovery=="PENDING")
            precondition(item.guidance.contains(phrase) && item.guidance.contains("Don’t start a second run"))
            precondition(!item.canOffer && item.safeRepairs.isEmpty && item.statusOnly)
            precondition(item.editorTimeline.count==3 && item.editorTimeline[0]=="Recovery checks · 3")
            precondition(item.editorTimeline[1].hasPrefix("Last check ") && item.editorTimeline[2].hasPrefix("Scheduled check "))
            let checked=try await JobRecovery.status(item,project:project){path,body in
                precondition(path==status && body==nil)
                return fields
            }
            precondition(item==checked)
        }
        for patch:JSON in [
            ["editorRecovery":"private-code"],["editorRecoveryReason":"private-code"],
            ["editorRecovery":NSNull(),"editorRecoveryReason":"private-code"],
            ["editorRecoveryAt":-2,"editorRecoveryAttempts":-4,"dueAt":999_999_999_999]
        ] {
            let item=try row(original.merging(patch){_,new in new})
            precondition(item.statusOnly && !item.guidance.contains("private-code"))
            precondition(!item.title.contains("private-code") && item.safeRepairs.isEmpty)
            if patch["editorRecoveryAt"] != nil {precondition(item.editorTimeline.isEmpty)}
        }
        let prevented=try? await JobRecovery.perform(pending,to:.repair(.job),project:project){_,_ in
            preconditionFailure("Editor recovery cannot trigger a cleanup or rerun")
        }
        precondition(prevented==nil)
        let clean:JSON=["projectId":project,"jobId":job,"generation":1,"mode":"cloud","kind":"companion-native"]
        for state in ["finished","closed"] {
            let checked=try await JobRecovery.status(pending,project:project){path,body in
                precondition(path==status && body==nil)
                return clean.merging(["editorState":state,"editorSeen":1_900_000_050,"status":"FAILED",
                                      "providerFailure":state=="finished" ? "unity-tests":"unity-execution"]){_,new in new}
            }
            precondition(!checked.editorPending && checked.title.contains("Job failed"))
            precondition(checked.editorTimeline.count==1 && checked.editorTimeline[0].hasPrefix("Unity status updated "))
            if state=="finished" {
                precondition(checked.title.contains("result received") && checked.guidance.contains("failing tests"))
            } else {
                precondition(checked.recoveryNote?.contains("before the Editor started")==true)
            }
        }

        for status in ["COMPLETE","FAILED","EXPIRED"] {
            let fields:JSON=["editorState":"quarantined","editorSeen":1_900_000_050,"status":status,
                             "cleanupState":"NEEDS_REPAIR","repairScopes":["job"]]
            let stopped=try row(clean.merging(fields){_,new in new})
            precondition(stopped.quarantined && stopped.statusOnly && stopped.title=="Unity stopped · no result recovered")
            precondition(stopped.editorTimeline.count==1 && stopped.guidance.contains("operator confirmed"))
            precondition(stopped.guidance.contains("will not run it again") && stopped.safeRepairs.isEmpty && !stopped.canOffer)
        }
        let contradictory=try row(original.merging(["editorState":"quarantined"]){_,new in new})
        precondition(contradictory.editorTimeline.isEmpty && contradictory.title.contains("no result recovered"))
        let queued=clean.merging(["status":"QUEUED","outboxState":"NEEDS_REPAIR","repairScopes":["outbox"]]){_,new in new}
        let prior=try row(queued)
        precondition(prior.safeRepairs==[.outbox])
        let held=queued.merging(["waitReason":"project-hold","dueAt":1_900_000_000]){_,new in new}
        // A hold can begin between the confirmation sheet and the write. Only
        // the read may occur even though the generation and repair flags match.
        var reads=0
        let changed=try await JobRecovery.perform(prior,to:.repair(.outbox),project:project){path,body in
            reads+=1
            precondition(path==status && body==nil)
            return held
        }
        let waiting=changed.row
        precondition(changed.outcome == .changed && reads==1)
        precondition(waiting.title=="Queued · project on hold" && waiting.guidance.contains("still queued"))
        precondition(waiting.safeRepairs.isEmpty && !waiting.canOffer && waiting.editorTimeline.isEmpty)
        let preventedDelivery=try? await JobRecovery.perform(waiting,to:.repair(.outbox),project:project){_,_ in
            preconditionFailure("A project hold cannot trigger another delivery")
        }
        precondition(preventedDelivery==nil)
        let parked:JSON=["projectId":project,"jobId":job,"generation":1,"mode":"local","kind":"codex","status":"WAITING"]
        for patch:JSON in [["waitReason":"project-hold"],["editorRecovery":"PENDING"]] {
            let blocked=try row(parked.merging(patch){_,new in new})
            let offer=try? await JobRecovery.perform(blocked,to:.offer(target),project:project){_,_ in
                preconditionFailure("Unresolved work cannot move to another desktop")
            }
            precondition(offer==nil && !blocked.canOffer)
        }
        print("Unity recovery, terminal results, project holds and read-only preflight passed")
    }
}


extension TestJobRecovery {
    @MainActor static func desktopPickup(_ project:String,_ job:String,_ prior:String,_ target:JobRecovery.Target) async throws {
        let status="jobs/"+job+"/status",offer="jobs/"+job+"/offer"
        let base:JSON=["projectId":project,"jobId":job,"kind":"codex","mode":"local","status":"WAITING",
                       "generation":4,"device":prior,"repairScopes":[]]
        let waiting=base.merging(["pickupProtocol":1,"waitReason":"execution-unconfirmed"]){_,new in new}
        func record(_ fields:JSON)throws->JobRecovery.Record {try JobRecovery.decode(fields)}
        func rejected(_ row:JobRecovery.Record,_ action:JobRecovery.Action) async {
            let result=try? await JobRecovery.perform(row,to:action,project:project){_,_ in
                preconditionFailure("Unreviewed or unsupported pickup reached transport")
            }
            precondition(result==nil)
        }
        let review=JobRecovery.Action.retryAfterReview(target)
        let ordinary=JobRecovery.Action.offer(target)
        let warning=review.explanation(previous:"Office desktop")
        precondition(warning.contains("Office desktop") && warning.contains(target.label))
        precondition(warning.contains("duplicate changes or charges") && warning.contains("saved result"))
        let pending=try record(waiting)
        precondition(pending.pickup == .reviewRetry && !pending.canOffer && pending.canChooseDesktop)
        precondition(pending.guidance.contains("paid services") && pending.title=="Desktop result unconfirmed")
        await rejected(pending,ordinary)
        // Missing or newer protocol versions cannot inherit a consent decision.
        for patch:JSON in [
            ["pickupProtocol":NSNull()],["pickupProtocol":2],["device":NSNull()],
            ["retryAfterGeneration":0],["retryAfterGeneration":4],["waitReason":"unknown"],
            ["waitReason":"lease-lost","pickupProtocol":NSNull()],
            ["waitReason":"interrupted","pickupProtocol":NSNull()],
            ["waitReason":"declined","pickupProtocol":2],["waitReason":NSNull()],
            ["repairScopes":["outbox"]],["effectState":"UNCERTAIN"]
        ] {
            let item=try record(waiting.merging(patch){_,new in new})
            precondition(!item.canChooseDesktop)
            await rejected(item,ordinary)
            await rejected(item,review)
        }
        for reason in ["declined","offer-timeout","lease-lost","interrupted"] {
            var fields=base
            fields["waitReason"]=reason
            if ["lease-lost","interrupted"].contains(reason) {fields["pickupProtocol"]=1}
            let item=try record(fields)
            precondition(item.canOffer && item.canChooseDesktop)
            await rejected(item,review)
            var calls=0
            let attempt=try await JobRecovery.perform(item,to:ordinary,project:project){path,body in
                calls+=1
                if let body {
                    precondition(path==offer && Set(body.keys)==["generation","device"])
                    return ["status":"LOCAL","generation":5,"device":target.id]
                }
                precondition(path==status)
                if calls==1 {return fields}
                return base.merging(["status":"LOCAL","generation":5,"device":target.id]){_,new in new}
            }
            precondition(calls==3 && attempt.outcome == .offered)
        }

        // A late original result, new generation, changed phone view, or removal
        // of protocol support between review and preflight prevents the write.
        for patch:JSON in [
            ["status":"COMPLETE"],["generation":5],["device":target.id],["pickupProtocol":NSNull()],
            ["waitReason":"declined"],["retryAfterGeneration":3]
        ] {
            var calls=0
            let changed=try await JobRecovery.perform(pending,to:review,project:project){path,body in
                calls+=1
                precondition(path==status && body==nil)
                return waiting.merging(patch){_,new in new}
            }
            precondition(calls==1 && changed.outcome == .changed)
        }
        let ack:JSON=["generation":5,"device":target.id,"retryAfterGeneration":4,"status":"LOCAL"]
        let advanced=base.merging(ack){_,new in new}
        for scenario in ["success","lost","complete","missing-ack","wrong-ack","lost-and-no-proof",
                         "wrong-proof","other-target","other-generation","late-finish","other-phone"] {
            var calls=[String]()
            let result=try await JobRecovery.perform(pending,to:review,project:project){path,body in
                calls.append(path)
                if let body {
                    precondition(path==offer && calls.count==2)
                    precondition(Set(body.keys)==["generation","device","confirmRetry"])
                    precondition(body["generation"] as? Int==4 && body["device"] as? String==target.id && body["confirmRetry"] as? Bool==true)
                    switch scenario {
                    case "lost","lost-and-no-proof":throw URLError(.timedOut)
                    case "other-phone","late-finish":throw Issue.conflict
                    case "missing-ack":return ack.filter{$0.key != "retryAfterGeneration"}
                    case "wrong-ack":return ack.merging(["retryAfterGeneration":3]){_,new in new}
                    default:return ack
                    }
                }
                precondition(path==status)
                if calls.count==1 {return waiting}
                switch scenario {
                case "complete":return advanced.merging(["status":"COMPLETE"]){_,new in new}
                case "lost-and-no-proof":return advanced.filter{$0.key != "retryAfterGeneration"}
                case "wrong-proof":return advanced.merging(["retryAfterGeneration":3]){_,new in new}
                case "other-target":return advanced.merging(["device":prior]){_,new in new}
                case "other-generation":return advanced.merging(["generation":6]){_,new in new}
                case "late-finish":return base.merging(["status":"COMPLETE"]){_,new in new}
                default:return advanced
                }
            }
            precondition(calls==[status,offer,status])
            switch scenario {
            case "success","lost","complete":
                precondition(result.outcome == .offered && result.row.retryHistory != nil)
            case "other-phone","late-finish":
                precondition(result.outcome == .changed)
            default:precondition(result.outcome == .unconfirmed)
            }
        }
        print("Desktop pickup passed for legacy compatibility, reviewed retries, changed owners, late results and lost replies")
    }
}


extension TestJobRecovery {
    // Optional offline service-fixture input. Only public /status responses
    // and /offer requests/acknowledgements are needed, never a claim or token.
    @MainActor static func pickupWire() async throws {
        let data=FileHandle.standardInput.readDataToEndOfFile()
        let cases=try JSONSerialization.jsonObject(with:data) as! [JSON]
        var reviewed=Set<Bool>()
        for test in cases {
            let before=test["before"] as! JSON,after=test["after"] as! JSON
            let request=test["request"] as! JSON,ack=test["ack"] as! JSON
            let row:JobRecovery.Record=try JobRecovery.decode(before)
            let target=JobRecovery.Target(id:request["device"] as! String,name:"Desktop",localProject:row.projectId)
            let retry=request["confirmRetry"] as? Bool==true
            reviewed.insert(retry)
            let action:JobRecovery.Action=retry ? .retryAfterReview(target):.offer(target)
            var calls=0
            let result=try await JobRecovery.perform(row,to:action,project:row.projectId){path,body in
                calls+=1
                if let body {
                    precondition(calls==2 && path=="jobs/"+row.id+"/offer" && NSDictionary(dictionary:body).isEqual(to:request))
                    return ack
                }
                precondition(path=="jobs/"+row.id+"/status")
                return calls==1 ? before:after
            }
            precondition(calls==3 && result.outcome == .offered)
        }
        precondition(reviewed==[true,false])
        print("Local service fixtures passed for \(cases.count) desktop pickup decisions and saved acknowledgements")
    }
}

extension TestJobRecovery {
    @MainActor static func passiveRefresh(_ owner:String,_ project:String,_ original:JSON) async throws {
        let epoch=UUID()
        let row:JobRecovery.Record=try JobRecovery.decode(original)
        var count=0
        let first=try await JobRecovery.read(project:project,attention:true,cursor:nil,owner:owner,maxPages:1){path,body in
            precondition(path=="jobs/page" && body?["cursor"]==nil)
            count+=1
            return ["jobs":[],"next":"carry","reads":1000]
        }
        precondition(first.reads==1 && count==1)
        func start() -> JobRecovery.Scan {.init(project:project,owner:owner,attention:true,epoch:epoch,depth:2)}
        var scan=start()
        let pending=try scan.accept(first,prior:[row],project:project,owner:owner,attention:true,epoch:epoch)
        precondition(pending==nil && scan.cursor=="carry")
        let second=try await JobRecovery.read(project:project,attention:true,cursor:scan.cursor,owner:owner,maxPages:1){path,body in
            precondition(path=="jobs/page" && body?["cursor"] as? String=="carry")
            count+=1
            return ["jobs":[original],"next":"next"]
        }
        let result=try scan.accept(second,prior:[],project:project,owner:owner,attention:true,epoch:epoch)
        precondition(count==2 && result?.jobs==[row] && result?.reads==2 && result?.next=="next")
        func reject(_ page:JobRecovery.Page,account:String=owner,workspace:String=project,filter:Bool=true,
                    token:UUID=epoch,prior:[JobRecovery.Record]=[])throws {
            var scanner=start()
            _=try scanner.accept(first,prior:prior,project:project,owner:owner,attention:true,epoch:epoch)
            do {
                _=try scanner.accept(page,prior:prior,project:workspace,owner:account,attention:filter,epoch:token)
                preconditionFailure("Retired or mismatched recovery page was accepted")
            } catch {}
        }
        try reject(first)
        try reject(second,account:UUID().uuidString.lowercased())
        try reject(second,workspace:UUID().uuidString.lowercased())
        try reject(second,filter:false)
        try reject(second,token:UUID())
        let newer:JobRecovery.Record=try JobRecovery.decode(original.merging(["generation":2]){_,v in v})
        try reject(second,prior:[newer])
        let adjusted:JobRecovery.Record=try JobRecovery.decode(original.merging(["saved":10]){_,v in v})
        try reject(second,prior:[adjusted])
        let foreign:JobRecovery.Record=try JobRecovery.decode(original.merging(["accountId":UUID().uuidString.lowercased()]){_,v in v})
        try reject(.init(jobs:[foreign],next:nil))
        print("PASS • passive recovery refresh preserves pagination and rejects old account, project, epoch and job responses")
    }
}
