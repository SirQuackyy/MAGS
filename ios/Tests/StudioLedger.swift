import Foundation

@main
struct LedgerTests {
    static func main() throws {
        let folder=FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at:folder,withIntermediateDirectories:true)
        defer {try? FileManager.default.removeItem(at:folder)}
        func id()->String {UUID().uuidString.lowercased()}
        let scope=try StudioLedger.Scope(id(),id(),id(),id())
        var local=try StudioLedger.open(scope,at:folder)
        let item=try local.enqueue("pause-auto",3,nil)
        try local.save(at:folder)
        var disk=try StudioLedger.open(scope,at:folder)
        let retry=try disk.enqueue("pause-auto",4,nil)
        precondition(item.id==retry.id && retry.revision==3)
        let other=try StudioLedger.Scope(id(),scope.device,scope.project,scope.target)
        let isolated=try StudioLedger.open(other,at:folder)
        precondition(isolated.intents.isEmpty)
        try FileManager.default.copyItem(at:folder.appendingPathComponent(scope.file),to:folder.appendingPathComponent(other.file))
        do { _=try StudioLedger.open(other,at:folder);fatalError() }catch StudioLedger.Failure.scope {}
        var msg:[String:Any]=["target":scope.target,"projectId":scope.project,"highWater":103,"sequence":103,
            "revision":203,"saved":999,"reset":true,"changes":[],"snapshot":"a","active":1,"total":1001,"complete":true]
        try disk.advance(msg,after:0)
        msg["highWater"]=106;msg["sequence"]=106;msg["reset"]=false;msg["revision"]=206
        let completed:[String:Any]=["sequence":106,"receipts":[["id":item.id,"state":"started"]]]
        msg["changes"]=[completed]
        do{try disk.advance(msg,after:103);fatalError()}catch StudioLedger.Failure.gap{}
        precondition(disk.cursor==103 && disk.intents[0].state=="pending")
        msg["changes"]=[["sequence":104],["sequence":105],completed]
        try disk.advance(msg,after:103)
        do{try disk.acknowledged(107);fatalError()}catch StudioLedger.Failure.gap{}
        try disk.acknowledged(106)
        try disk.acknowledged(105)
        try disk.save(at:folder)
        do{try disk.advance(msg,after:103);fatalError()}catch StudioLedger.Failure.gap{}
        let reopened=try StudioLedger.open(scope,at:folder)
        precondition(reopened.cursor==106 && reopened.delivered==106 && reopened.intents.count==1 && reopened.intents[0].state=="started")
        msg["target"]=id()
        do{try disk.advance(msg,after:106);fatalError()}catch StudioLedger.Failure.scope{}
        print("PASS idempotent retry, stale account/device isolation, missing events, duplicate 106 and persisted restart")
    }
}
