// swiftc -D COMPANION_TEST MAGS/{Project,Transport}.swift Tests/MoviePlayback.swift -o "$TMPDIR/check-movie"
import Foundation

@main struct CheckMoviePlayback {
    struct Fixture:Decodable {
        let scope:String,feed:String,receipt:FilmFeed
    }

    static func main() async throws {
        guard CommandLine.arguments.count==3 else {throw Issue.invalid}
        let rendered=try Data(contentsOf:URL(fileURLWithPath:CommandLine.arguments[1]))
        let wire=try Data(contentsOf:URL(fileURLWithPath:CommandLine.arguments[2]))
        let fixture=try JSONDecoder().decode(Fixture.self,from:wire)
        let object=try JSONSerialization.jsonObject(with:wire) as! [String:Any]
        let receipt=try JSONSerialization.data(withJSONObject:object["receipt"]!)
        let cut=fixture.receipt.cut!
        let profile=try Profile.accountProject("00000000-0000-4000-8000-000000000001")
        precondition(cut.state=="ready" && cut.voice=="ElevenLabs v4" && cut.duration==45)
        precondition(cut.hash==rendered.digest && cut.parts?.count==2)
        var objects=[String:Data]()
        for offset in stride(from:0,to:rendered.count,by:4194304) {
            let part=rendered.subdata(in:offset..<min(offset+4194304,rendered.count))
            objects[part.digest]=part
        }
        let blocks=objects
        func transport(corrupt:String?=nil,filmResponse:Data=receipt)->Transport {
            Transport(profile:profile,token:"offline-fixture") { request in
                let path=request.url!.path
                let bytes:Data
                if path.hasSuffix("/desktop-requests/"+fixture.scope+"/"+fixture.feed) {
                    let body=try JSONSerialization.jsonObject(with:request.httpBody!) as! [String:String]
                    precondition(body["op"]=="cloud-film-get" && body["idea"]==cut.idea)
                    bytes=filmResponse
                } else {
                    let part=request.url!.lastPathComponent
                    guard path.hasSuffix("/objects/"+fixture.scope+"/"+part),let block=blocks[part] else{throw Issue.invalid}
                    if part==corrupt {
                        var changed=block
                        changed[changed.startIndex]^=1
                        bytes=changed
                    }else{
                        bytes=block
                    }
                }
                return (bytes,HTTPURLResponse(url:request.url!,statusCode:200,httpVersion:nil,headerFields:nil)!)
            }
        }
        let api=transport()
        let pendingReceipt=try JSONSerialization.data(withJSONObject:[
            "capable":true,"cut":["id":cut.id,"idea":cut.idea,"mode":"narrate",
                                  "state":"rendering","receipt":"unverified"]
        ])
        let pending=try await transport(filmResponse:pendingReceipt).film(cut.idea,feed:fixture.feed,scope:fixture.scope,cloud:true)
        precondition(pending.cut?.awaitingVerification==true)
        let live=try await api.film(cut.idea,feed:fixture.feed,scope:fixture.scope,cloud:true)
        precondition(live.cut?.awaitingVerification==false)
        let movie=try await api.movie(live.cut!,scope:fixture.scope)
        defer { try? FileManager.default.removeItem(at:movie) }
        let downloaded=try Data(contentsOf:movie)
        precondition(downloaded==rendered)
        do {
            let bad=try await transport(corrupt:cut.parts!.last!).movie(cut,scope:fixture.scope)
            try? FileManager.default.removeItem(at:bad)
            preconditionFailure("Corrupted second movie block was accepted")
        }catch Issue.invalid {}
        print("Companion verified the recovered two-block MP4 and refused a corrupted second block.")
    }
}
