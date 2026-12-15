import Foundation

@main struct ArtifactContract {
    static func main() throws {
        let job=Job(id:"job",state:"done",commit:"workspace",input:"sha",revision:1,index:0,plan:["project.run"],outputs:[])
        func parsed(_ tool:String,_ structured:[String:Any],parts:[[String:Any]]=[],id:String="job") throws -> JobArtifacts {
            let result:[String:Any]=["structuredContent":structured,"content":parts]
            return .inspect(try JSONSerialization.data(withJSONObject:["job":id,"input":"sha","tool":tool,"result":result]),job:job)
        }
        let source="cloud-"+UUID().uuidString.lowercased()
        let reviewJob=Job(id:source,state:"done",commit:"workspace",input:"sha",revision:1,index:0,plan:["project.run"],outputs:[])
        func receipt(_ name:String,_ obj:[String:Any]) throws -> JobArtifacts {
            return .inspect(try JSONSerialization.data(withJSONObject:["job":source,"input":"sha","tool":name,"result":obj]),job:reviewJob)
        }
        let accepted=try receipt("submit_for_review",["structuredContent":["queued":true,"source":source] as [String:Any]])
        let unrelated=try receipt("submit_for_review",["structuredContent":["queued":true,"source":"cloud-"+UUID().uuidString.lowercased()] as [String:Any]])
        let viaAgent=try receipt("codex",["_meta":["assetReviews":[["source":source],["source":"invalid"],["source":source]]]])
        precondition(accepted.reviews==[source] && unrelated.reviews.isEmpty && viaAgent.reviews==[source])
        let scope=String(repeating:"7",count:40),hash=String(repeating:"a",count:64)
        let blob=Entry.Blob(h:hash,size:1,parts:[hash])
        for (file,kind) in [("Track.ogg","audio"),("Animations/Fall.fbx","animation"),("Models/Prop.fbx","model"),("Badge.png","sprite"),("VFX/Glow.png","vfx"),("Panel.uxml","ui")] {
            let part=Entry(path:"Art/"+file,blob:blob)
            precondition(StagedReviewInput(scope:scope,entry:part)?.kind==kind)
        }
        let original="Art/Coin.png",dest="Assets/_Project/Art/Sprites/Cloud/Coin.png"
        let frozen="_Staging/Workflows/"+source+"/"+dest
        let asset=WorkflowRecord.StandaloneAsset(source:source,files:[.init(path:frozen,original:original,target:dest,hash:hash,bytes:1)],previews:[])
        let inputs=[Entry(path:original,blob:blob),Entry(path:frozen,blob:blob)]
        precondition(asset.matches(inputs,source:source) && StagedReviewInput(scope:scope,entry:inputs[1])==nil)
        precondition(!asset.matches([inputs[1]],source:source) && !asset.matches(inputs,source:"other"))
        precondition(!asset.matches(inputs+[Entry(path:dest.uppercased()+".meta",blob:blob)],source:source))
        print("PASS • six review presets, exact job and Codex review references, source versions and destination collisions")
        var report:[String:Any]=["scene":"Assets/Scenes/Room.unity","compiler":"csc","focus":"all",
            "findings":[["group":"audio","level":"warning","object":"Room/Speaker","note":"Two listeners"]],
            "counts":["audio":1],"total":1,"metrics":["objects":20,"inspected":20],"truncated":false,"limited":false]
        let editorMeta:[String:Any]=["runtime":"unity-agentbridge","editorExit":0,"savedFiles":0]
        let scene=try receipt("unity_live_eval",["structuredContent":report,"_meta":editorMeta])
        guard let check=scene.inspection else {preconditionFailure()}
        precondition(check.total==1 && check.brief(check.findings[0]).contains("Room/Speaker"))
        let noProof=try receipt("unity_live_eval",["structuredContent":report])
        precondition(noProof.inspection==nil)
        report["scene"]="Assets/../Room.unity"
        precondition(SceneInspection.read(report)==nil)
        report["scene"]="Assets/Room.unity"
        report["total"]=2
        precondition(SceneInspection.read(report)==nil)
        print("PASS • scene inspection evidence, issue brief, scene path and summary checks")
        let uid=String(repeating:"1",count:32)
        let thumbnail="https://media.sketchfab.com/models/\(uid)/thumbnails/\(uid)/\(uid).jpeg"
        let hit:[String:Any]=["source":"sketchfab","id":uid,"name":"Windmill","author":"MAGS","license":"CC0","verdict":["verdict":"allowed"],"thumbnail":thumbnail,"page":"https://other.invalid/"]
        let search=try parsed("extmodels_search",["models":[hit,hit]])
        precondition(search.listings.count==1 && search.listings[0].allowed)
        precondition(search.listings[0].url.host=="sketchfab.com" && search.listings[0].thumbnail?.absoluteString==thumbnail)
        var invalid=hit
        for value in ["https://media.sketchfab.com.example.org/","file:///tmp/secret",thumbnail+"?private",thumbnail+"/../x"] {
            invalid["thumbnail"]=value
            precondition(ModelListing(invalid)?.thumbnail==nil)
        }
        invalid["id"]="../file"
        precondition(ModelListing(invalid)==nil)
        let wrong=try parsed("extmodels_search",["models":[hit]],id:"different")
        precondition(wrong.listings.isEmpty && wrong.tool==nil)
        let image:[String:Any]=["type":"image","name":"studio.png","data":"iVBORw0KGgo=","mimeType":"image/png"]
        let model=try parsed("blender_queue_lock",["triangles":1516,"meshes":3,"clips":1],parts:[image])
        precondition(model.items.first?.detail=="Camera render" && model.summary?.hasPrefix("3 meshes")==true)
        let shot=try parsed("cutscene_preview",["shots":[["name":"A"],["name":"B"]],"sheet":"overview.jpg"],
                            parts:[["text":"Shot list"],image,["name":"Shots-overview.jpg","data":"/9j/"]])
        precondition(shot.items.prefix(2).map(\.detail)==["All views","Single view"] && shot.summary?.hasPrefix("2 frames")==true)
        precondition(JobArtifacts.name(Data("GIF89a".utf8))=="Output.gif")
        print("PASS • verified model listings, URL restrictions, receipt binding, animation and preview order")
    }
}
