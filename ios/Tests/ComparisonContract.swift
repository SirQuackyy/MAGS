// swiftc -D JOB_RECOVERY_TEST MAGS/{JobRecovery,Project,Transport}.swift Tests/ComparisonContract.swift -o "$TMPDIR/compare"
// MAGS_TEST_COMPARISON_WIRE optionally selects the broker's offline handler fixture.
import Foundation

@main struct ComparisonContract {
    typealias JSON=[String:Any]
    typealias Scope=JobRecovery.ComparisonScope
    static func id()->String {UUID().uuidString.lowercased()}
    @MainActor static func main() async throws {
        let owner=id(),project=id(),job=id(),a=id(),b=id(),session=UUID()
        let scope=Scope(owner:owner,project:project,job:job,session:session)
        let saved:JSON=["jobId":job,"projectId":project,"kind":"codex","mode":"local","status":"LOCAL",
                        "generation":5,"retryAfterGeneration":3,"device":b,"saved":11]
        func merge(_ data:JSON,_ new:JSON)->JSON {data.merging(new){_,v in v}}
        let complete=merge(saved,["status":"COMPLETE","saved":13])
        let row:JobRecovery.Record=try JobRecovery.decode(saved)
        let current:JSON=["generation":5,"device":b,"text":"A\r\nB\nC"]
        let first:JSON=["generation":3,"device":a,"text":"A\r\n[link](scheme:payload)\nC"]
        let second:JSON=["generation":2,"device":b,"text":"Independent older output"]
        let third:JSON=["generation":1,"device":a,"text":"First recorded output"]
        let comparison:JSON=["projectId":project,"jobId":job,"accepted":current,"earlier":[first,second,third]]
        let pending=merge(comparison,["accepted":NSNull()])
        let wrongScopes=[Scope(owner:id(),project:project,job:job,session:session),
                         Scope(owner:owner,project:id(),job:job,session:session),
                         Scope(owner:owner,project:project,job:id(),session:session),
                         Scope(owner:owner,project:project,job:job,session:UUID())]
        var calls=[String]()
        func read(_ input:JSON,_ status:JSON,initial:JobRecovery.Record?=nil,
                  changed:Scope?=nil,after:Int=1) async throws -> JobRecovery.Comparison {
            calls=[]
            return try await JobRecovery.compare(initial ?? row,scope:scope,active:{
                if let changed,calls.count>=after{return changed}
                return scope
            }){path,body in
                precondition(body==nil && calls.count<2)
                precondition(path=="jobs/"+job+(calls.isEmpty ? "/comparison":"/status"))
                calls.append(path)
                return calls.count==1 ? input:status
            }
        }
        let waiting=try await read(pending,saved)
        precondition(calls.count==2 && waiting.accepted==nil && waiting.earlier.map(\.generation)==[3,2,1])
        let resolved=try await read(comparison,complete)
        precondition(resolved.accepted?.device==b && resolved.earlier.first?.text==first["text"] as? String)
        precondition(resolved.accepted!.difference(from:resolved.earlier[0])?.line==2)
        precondition(resolved.accepted!.difference(from:resolved.accepted!)==nil)
        let empty=try await read(merge(pending,["earlier":[]]),saved)
        precondition(empty.earlier.isEmpty && empty.accepted==nil)
        // A receipt can legitimately come from the same installation as a
        // superseded generation. The generation is the ordering authority.
        let same=try await read(merge(comparison,["earlier":[second]]),complete)
        precondition(same.earlier[0].device==same.accepted?.device)
        for changed in wrongScopes {
            for stage in 0...2 {
                let reply=try? await read(comparison,complete,changed:changed,after:stage)
                precondition(reply==nil && calls.count==stage)
            }
        }
        for field in [["mode":"api"],["kind":"check"],["pickupProtocol":2],["retryAfterGeneration":5],
                      ["retryAfterGeneration":0],["device":"unverified"],["accountId":id()],["jobId":id()]] as [JSON] {
            let invalid:JobRecovery.Record=try JobRecovery.decode(merge(saved,field))
            let blocked=try? await read(comparison,complete,initial:invalid)
            precondition(blocked==nil && calls.isEmpty)
        }
        var absent=comparison;absent.removeValue(forKey:"accepted")
        let malformed:[JSON]=[absent,merge(comparison,["projectId":id()]),merge(comparison,["jobId":id()]),
            merge(comparison,["extra":"untrusted"]),merge(comparison,["earlier":[second,first]]),
            merge(comparison,["earlier":[first,first]]),merge(comparison,["earlier":[first,second,third,third]]),
            merge(comparison,["earlier":[merge(first,["generation":4])]]),merge(comparison,["accepted":first]),
            merge(comparison,["accepted":merge(current,["device":a])]),merge(comparison,["accepted":merge(current,["generation":true])]),
            merge(comparison,["earlier":[merge(first,["generation":1.5])]]),merge(comparison,["accepted":merge(current,["source":"unknown"])])]
        for raw in malformed {
            let result=try? await read(raw,complete)
            precondition(result==nil)
        }
        for field in [["jobId":id()],["projectId":id()],["accountId":id()],["generation":6],
                      ["device":a],["retryAfterGeneration":1],["status":"RUNNING"],["saved":10]] as [JSON] {
            let bad=try? await read(comparison,merge(complete,field))
            precondition(bad==nil && calls.count==2)
        }
        let raced=try? await read(pending,complete)
        precondition(raced==nil)
        let completedRow:JobRecovery.Record=try JobRecovery.decode(complete)
        let regressed=try? await read(pending,saved,initial:completedRow)
        precondition(regressed==nil)
        for invalid in ["","\r\n\t   ","bad\u{0000}","bad\u{0085}",String(repeating:"x",count:96_001),
                        String(repeating:"\"",count:74_749),String(repeating:"猫",count:49_833)] {
            let reply=try? JobRecovery.Answer(merge(first,["text":invalid]))
            precondition(reply==nil)
        }
        for valid in [String(repeating:"/",count:96_000),String(repeating:"\"",count:74_748),
                      String(repeating:"猫",count:49_832),String(repeating:"e\u{0301}",count:42_000)] {
            let answer=try JobRecovery.Answer(merge(first,["text":valid]))
            precondition(answer.pages.joined().utf8.elementsEqual(valid.utf8))
            precondition(answer.pages.allSatisfy{$0.unicodeScalars.count<=JobRecovery.Answer.pageSize})
        }
        let expired=Task { @MainActor in
            try await JobRecovery.compare(row,scope:scope,active:{scope}) {path,body in
                precondition(body==nil && path.hasSuffix("/comparison"))
                withUnsafeCurrentTask{$0?.cancel()}
                return comparison
            }
        }
        do { _=try await expired.value;fatalError("Cancelled text was displayed") }catch is CancellationError{}
        if let path=ProcessInfo.processInfo.environment["MAGS_TEST_COMPARISON_WIRE"] {
            try await wire(path)
        }
        print("PASS F05 · bounded read-only result comparison, pending and accepted receipts, takeover and session changes")
    }
    @MainActor static func wire(_ path:String) async throws {
        let fixture=try JSONSerialization.jsonObject(with:Data(contentsOf:URL(fileURLWithPath:path))) as! JSON
        for name in ["empty","pending","complete"] {
            let item=fixture[name] as! JSON,status=item["status"] as! JSON,raw=item["comparison"] as! JSON
            let row:JobRecovery.Record=try JobRecovery.decode(status)
            let context=Scope(owner:row.accountId ?? id(),project:row.projectId,job:row.id,session:UUID())
            var reads=0
            let result=try await JobRecovery.compare(row,scope:context,active:{context}){endpoint,body in
                precondition(body==nil && endpoint=="jobs/"+row.id+(reads==0 ? "/comparison":"/status"))
                reads+=1
                return reads==1 ? raw:status
            }
            precondition(reads==2 && result.earlier.isEmpty==(name=="empty"))
            precondition((result.accepted != nil)==(name=="complete"))
            if name != "empty" {
                let receipt=fixture["receipt"] as! JSON
                precondition(receipt["retained"] as? Bool==true && receipt["jobId"] as? String==row.id &&
                    receipt["projectId"] as? String==row.projectId && result.earlier.contains{
                        $0.generation==receipt["generation"] as? Int && $0.device==receipt["device"] as? String
                    })
            }
        }
        print("PASS F05 · actual account handler comparison and retained answer receipt")
    }
}
