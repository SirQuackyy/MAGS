import Foundation

@main struct ArtifactContract {
    static func main() throws {
        let job=Job(id:"job",state:"done",commit:"workspace",input:"sha",revision:1,index:0,plan:["project.run"],outputs:[])
        func parsed(_ tool:String,_ structured:[String:Any],parts:[[String:Any]]=[],id:String="job") throws -> JobArtifacts {
            let result:[String:Any]=["structuredContent":structured,"content":parts]
            return .inspect(try JSONSerialization.data(withJSONObject:["job":id,"input":"sha","tool":tool,"result":result]),job:job)
        }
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
