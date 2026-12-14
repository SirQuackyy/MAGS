import Foundation

// Desktop-only doubles keep this contract away from the system browser and Keychain.
struct Credential { let subject,access:String; let expires:Date }
enum KeyStore {
    static func load(_ key:String) -> Credential? { fatalError() }
    static func delete(_ key:String) throws { fatalError() }
    static func save(_ grant:Credential,key:String) throws { fatalError() }
}
struct SignIn {
    func login(_ p:Profile) async throws -> Credential { fatalError() }
    func renew(_ p:Profile,old:Credential) async throws -> Credential { fatalError() }
}

@main struct Reconnect {
    @MainActor static func main() async throws {
        let dir=FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at:dir,withIntermediateDirectories:true)
        defer { try? FileManager.default.removeItem(at:dir) }
        let journal=Journal(file:dir.appendingPathComponent("journal"))
        let p=try Profile(api:"https://mags-test.example.workers.dev",origin:"https://test.auth.us-east-1.amazoncognito.com",clientId:"abcde123",commit:String(repeating:"a",count:40)).checked()
        try await offlineReview(p,dir)
        let old=Data("Desktop draft".utf8)
        let file=Entry(path:"Docs/level.md",blob:.init(h:old.digest,size:old.count,parts:[old.digest]))
        let first=try JSONEncoder().encode(Manifest(v:1,revision:1,parent:"",files:[file]))
        var pointer=Pointer(revision:1,digest:first.digest)
        var objects=[first.digest:first,old.digest:old]
        let job=Job(id:"level",state:"queued",commit:p.commit,input:old.digest,revision:1,index:0,plan:["level.preview","review"],outputs:[])
        let snap=try Snapshot().applying([Event(seq:1,type:"submit",job:job)])
        try journal.save(snap.enqueue(Draft.decision(job,approve:false,displayed:nil)))
        let studio=try Studio(journal:journal,workspaceName:"playtest")
        var writes=0,reads=0,decisions=0,heads=0
        let api=Transport(profile:p,token:"fixture") { req in
            let url=req.url!
            var status=200,data=Data()
            if url.path.contains("/commands") {
                decisions+=1
                status=409
            } else if url.path.contains("/events") {
                data=Data("[]".utf8)
            } else if url.path.contains("/files/") {
                if req.httpMethod=="PUT" {
                    writes+=1
                    let body=try JSONSerialization.jsonObject(with:req.httpBody!) as! [String:Any]
                    if body["expected"] as? Int == pointer.revision && body["parent"] as? String == pointer.digest {
                        pointer=Pointer(revision:pointer.revision+1,digest:body["digest"] as! String)
                        throw URLError(.networkConnectionLost)
                    }
                    status=409
                } else {
                    heads+=1
                    data=try JSONEncoder().encode(pointer)
                }
            } else if req.httpMethod=="PUT" {
                let bytes=req.httpBody!
                objects[bytes.digest]=bytes
                data=try JSONEncoder().encode(["digest":bytes.digest])
            } else {
                reads+=1
                data=objects[url.lastPathComponent]!
            }
            return (data,HTTPURLResponse(url:url,statusCode:status,httpVersion:nil,headerFields:nil)!)
        }
        // A conflicting command stays in its durable queue. File updates still flow.
        for _ in 0..<100 {
            do { try await studio.exchange(api);fatalError("Missed conflict") } catch Issue.conflict {}
        }
        precondition(studio.conflict && decisions==1 && reads==1 && heads==100)
        let saved=try journal.load()
        precondition(saved.outbox.count==1)
        guard let space=studio.space else { fatalError("Missing checkpoint") }
        let change="Rehearse jump on platform B"
        let updated=try await api.saveNote(change,entry:file,in:space)
        precondition(updated.head==pointer && pointer.revision==2 && writes==1)
        // Simulate loss of both the response and the application's previous state.
        let replay=try await api.saveNote(change,entry:file,in:space)
        precondition(replay.head==updated.head && pointer.revision==2)
        do { _=try await api.saveNote("Overwrite",entry:file,in:space);fatalError() } catch Issue.conflict {}
        do { try await studio.exchange(api);fatalError() } catch Issue.conflict {}
        precondition(studio.space?.head==updated.head && reads==2 && decisions==1)
        let text=try await api.contents(studio.space!.visible[0],in:studio.space!)
        precondition(text==Data(change.utf8))
        pointer=space.head
        do { try await studio.exchange(api);fatalError() } catch Issue.invalid {}
        pointer=Pointer(revision:2,digest:old.digest)
        do { try await studio.exchange(api);fatalError() } catch Issue.invalid {}
        precondition(studio.space?.head==updated.head)
        print("PASS • 100 polls, one manifest download, stale decision isolation, lost note acknowledgement, replay and rollback checks")
    }
}

extension Reconnect {
    @MainActor static func offlineReview(_ p:Profile,_ dir:URL) async throws {
        let journal=Journal(file:dir.appendingPathComponent("review.json"))
        let store=SavedResults(journal:journal)
        let layout=Data("fixture layout".utf8),result=Data("fixture dressing".utf8)
        let hash=result.digest
        try store.pin(result,as:hash)
        let isolated=SavedResults(journal:Journal(file:dir.appendingPathComponent("other.json")))
        let other=try isolated.read(hash)
        precondition(other==nil)
        do { try store.pin(layout,as:hash);fatalError() } catch Issue.invalid {}
        let local=journal.file.appendingPathExtension("results").appendingPathComponent(hash)
        try layout.write(to:local)
        do { _=try store.read(hash);fatalError() } catch Issue.invalid {}
        try store.pin(result,as:hash)
        for i in 1...7 {
            let data=Data([UInt8(i)])
            try store.pin(data,as:data.digest)
        }
        do { try store.pin(layout,as:layout.digest);fatalError() } catch Issue.full {}
        try store.pin(result,as:hash)
        let review=Job(id:"fixture",state:"review",commit:p.commit,input:Data("input".utf8).digest,revision:5,index:2,
                       plan:["level.preview","dressing.preview","review"],outputs:[layout.digest,hash])
        precondition(review.artifacts==[hash,layout.digest,review.input])
        let initial=Snapshot(cursor:5,jobs:[review.id:review],recent:[review.id])
        try journal.save(initial)
        let restored=try Studio(journal:journal,workspaceName:"playtest")
        guard let bytes=try restored.savedResults?.read(hash) else { fatalError() }
        let draft=try Draft.decision(review,approve:true,displayed:bytes.digest)
        try journal.save(restored.snapshot.enqueue(draft))
        let done=Job(id:review.id,state:"done",commit:p.commit,input:review.input,revision:6,index:3,
                     plan:review.plan,outputs:review.outputs)
        let receipt=Event(seq:6,type:"approve",job:done)
        var posts=[String](),applied=Set<String>()
        let api=Transport(profile:p,token:"fixture") { req in
            let url=req.url!
            let data:Data
            if url.path.hasSuffix("/commands") {
                let command=try JSONDecoder().decode(Command.self,from:req.httpBody!)
                precondition(command.type=="approve" && command.revision==5 && command.artifact==hash)
                posts.append(command.id)
                if applied.insert(command.id).inserted { throw Issue.lost }
                data=try JSONEncoder().encode(receipt)
            } else if url.path.hasSuffix("/events") {
                let feed = !applied.isEmpty && url.query=="after=5" ? [receipt] : []
                data=try JSONEncoder().encode(feed)
            } else {
                precondition(url.path.contains("/files/") && req.httpMethod=="GET")
                data=try JSONEncoder().encode(Pointer(revision:0,digest:""))
            }
            return (data,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        let first=try Studio(journal:journal,workspaceName:"playtest")
        do { try await first.exchange(api);fatalError() } catch Issue.lost {}
        let retry=try Studio(journal:journal,workspaceName:"playtest")
        precondition(retry.snapshot.outbox.first?.id==draft.id)
        try await retry.exchange(api)
        try await retry.exchange(api)
        let finalState=try journal.load()
        precondition(posts==[draft.id,draft.id] && applied.count==1)
        precondition(finalState.outbox.isEmpty && finalState.cursor==6 && finalState.jobs[review.id]==done)
        try store.clear()
        let removed=try store.read(hash)
        precondition(removed==nil)
        print("PASS • protected result isolation, corruption, capacity, approval restart and one simulated application")
    }
}
