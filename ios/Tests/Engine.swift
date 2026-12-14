import Foundation

@main struct VerifyEngine {
    static func main() throws {
        for mode in 0..<4 {
            let a=try Generated.make(mode:mode,width:48,height:32,seed:42,density:100)
            print(a.name,a.level.rooms.count,a.level.validation.pathLength ?? 0)
            if mode==0 {
                precondition(a.level.rooms.count==14 && a.level.validation.pathLength==73)
                if CommandLine.arguments.count==2 {
                    let desktop=try Data(contentsOf:URL(fileURLWithPath:CommandLine.arguments[1]))
                    let one=try JSONSerialization.jsonObject(with:desktop) as! NSDictionary
                    let two=try JSONSerialization.jsonObject(with:a.bytes) as! NSDictionary
                    precondition(one==two)
                    print("Matched every field of the packaged desktop MCP output")
                }
            }
        }
    }
}
