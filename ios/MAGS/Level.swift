import Foundation

struct Floorplan:Decodable {
    struct Checks:Decodable {
        var ok,goalReachable:Bool
        var pathLength:Int?
        var floorCells:Int
    }
    struct Room:Decodable { let id:Int }
    struct Ramp:Decodable { let x,y,from:Int; let dir:String }
    let heights:[String]?
    let ramps:[Ramp]?
    let grid:[String]
    let width,height,seed:Int
    let kind:String
    let rooms:[Room]
    let validation:Checks
}

struct Generated:Sendable {
    let bytes:Data
    let level:Floorplan
    var name:String { "\(level.kind)-\(level.seed)-\(bytes.digest.prefix(8)).level.json" }
    static func sideLimit(mode:Int)->Int { mode==2 ? 64 : 96 }
    static func make(mode:Int,width:Int,height:Int,seed:Int,density:Int) throws -> Generated {
        guard (0...3).contains(mode),(24...sideLimit(mode:mode)).contains(width),(24...sideLimit(mode:mode)).contains(height),
              (0...2147483647).contains(seed),(0...200).contains(density),
              let value=mags_layout(UInt32(mode),UInt32(width),UInt32(height),UInt32(seed),UInt32(density)) else { throw Issue.invalid }
        defer { mags_layout_free(value) }
        let data=Data(bytes:value,count:strlen(value))
        let map=try JSONDecoder().decode(Floorplan.self,from:data)
        guard map.width==width,map.height==height,map.seed==seed,map.validation.ok,map.validation.goalReachable,
              map.grid.count==height,map.grid.allSatisfy({$0.count==width}) else { throw Issue.invalid }
        return Generated(bytes:data,level:map)
    }
}
