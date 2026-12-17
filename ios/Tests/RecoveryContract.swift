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
        var paths=[String]()
        let legacy=try await JobRecovery.read(project:project,attention:true,cursor:nil){path,body in
            paths.append(path)
            if path=="jobs/page" { throw Issue.server(400) }
            precondition(body==nil)
            return ["jobs":[original]]
        }
        precondition(legacy.legacy && legacy.jobs.count==1 && paths==["jobs/page","jobs"])
        let denied=try? await JobRecovery.read(project:project,attention:true,cursor:nil){path,_ in
            precondition(path=="jobs/page")
            throw Issue.server(403)
        }
        precondition(denied==nil)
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
                return ["scheduled":true]
            }
            return flags
        }
        precondition(repaired.uncertain && repaired.safeRepairs.isEmpty)
        flags["effectState"]=nil
        flags["status"]="QUEUED"
        flags["repairScopes"]=["outbox"]
        let pending:JobRecovery.Record=try JobRecovery.decode(flags)
        precondition(pending.safeRepairs==[.outbox] && !pending.canOffer)
        print("Account recovery passed for scoped pagination, consent routing, lost replies, competing owners and quarantined effects")
    }
}
