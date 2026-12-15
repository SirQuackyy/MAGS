import Foundation

@main enum AgentRequestContract {
    static func main() throws {
        func rejects(_ test:() throws -> Void) {
            do {try test();fatalError("Unexpectedly allowed a stale or invalid request")} catch {}
        }
        let scope=try Workspace.scope(for:"Tidefall")
        let p=Profile(api:"https://unit.test.workers.dev",origin:"https://unit.auth.us-east-1.amazoncognito.com",clientId:"companion",commit:String(repeating:"b",count:40))
        let bytes=Data("x".utf8)
        let file=Entry(path:"Assets/Pier.prefab",blob:.init(h:bytes.digest,size:1,parts:[bytes.digest]))
        let head=Pointer(revision:41,digest:bytes.digest)
        let manifest=Manifest(v:1,revision:41,parent:"",files:[file])
        let w=Workspace(scope:scope,head:head,manifest:manifest)
        let ticket=UUID()
        func mac()throws->DesktopDevice {
            let raw:[String:Any]=["feed":"11112233-0000-0000-0000-000000000000","session":UUID().uuidString.lowercased(),"age":2,"online":true,"label":"Mac"]
            return try JSONDecoder().decode(DesktopDevice.self,from:JSONSerialization.data(withJSONObject:raw))
        }
        func make(_ text:String,_ plan:Bool=true,_ context:Entry?=nil,_ device:DesktopDevice?=nil)throws->AgentRequest {
            try .init(id:ticket,workspace:w,profile:p,mac:device,planning:plan,text:text,context:context)
        }
        let feature=try make(" Feature:  Light the pier ",true,file)
        let draft=try feature.cloudDraft()
        let object=try JSONSerialization.jsonObject(with:draft.payload!) as! [String:Any]
        precondition(feature.prompt.hasPrefix("feature: Light the pier") && feature.prompt.contains("Pier.prefab"))
        precondition(object["scope"] as? String==w.scope && object["digest"] as? String==head.digest)
        precondition(object["revision"] as? Int==41 && object["tool"] as? String=="codex")
        precondition((object["args"] as? [String:String])?["prompt"]==feature.prompt)
        let task=try make(" Read Docs ",false)
        precondition(!task.planning && task.prompt=="Read Docs")
        let a=try mac(), b=try mac()
        let request=try make("feature: Light the pier",false,nil,a)
        precondition(request.prompt=="Light the pier" && request.planning && request.id==ticket)
        try request.check(w,profile:p,devices:[a])
        rejects { _=try request.cloudDraft() }
        rejects { try request.check(w,profile:p,devices:[b]) }
        rejects { try request.check(w,profile:nil,devices:[a]) }
        rejects { try request.check(Workspace(scope:scope,head:.init(revision:42,digest:head.digest),manifest:manifest),profile:p,devices:[a]) }
        rejects { try task.check(Workspace(scope:"elsewhere",head:head,manifest:manifest),profile:p,devices:[]) }
        rejects { _=try make("Read",false,Entry(path:"Assets/Old.md",blob:file.blob)) }
        rejects { _=try make("feature: ") }
        rejects { _=try make("feature: approve feature invalid",true,nil,a) }
        rejects { _=try make("feature: apply workflow invalid",false) }
        rejects { _=try make("apply workflow bypass",false) }
        rejects { _=try make(String(repeating:"a",count:8192),false,file) }
        print("Agent request contracts passed")
    }
}
