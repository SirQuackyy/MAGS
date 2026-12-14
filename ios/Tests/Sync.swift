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
