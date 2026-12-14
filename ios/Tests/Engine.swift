import Foundation

@main struct VerifyEngine {
    static func main() throws {
        let rare=try Generated.make(mode:3,width:68,height:40,seed:1704009461,density:120)
        let route=try Course(rare.level)
        precondition(route.distance[route.start]==116)
        print("Verified a 116-step graybox after 12 rejected ramp arrangements")
        var checked=0
        for mode in 0..<4 {
            let limit=Generated.sideLimit(mode:mode)
            precondition(limit==(mode==2 ? 64 : 96))
            for (w,h) in [(24,24),(48,32),(24,limit),(limit,24),(limit,limit)] {
                for seed in [0,1,42,777,2147483647] {
                    for density in [0,100,200] {
                        let sample=try Generated.make(mode:mode,width:w,height:h,seed:seed,density:density)
                        let again=try Generated.make(mode:mode,width:w,height:h,seed:seed,density:density)
                        precondition(sample.bytes==again.bytes)
                        let tiles=sample.level.grid.joined()
                        precondition(tiles.filter{$0=="S"}.count==1 && tiles.filter{$0=="G"}.count==1)
                        precondition((sample.level.validation.pathLength ?? 0)>0)
                        let course=try Course(sample.level)
                        var run=Playthrough(course)
                        for index in course.tiles.indices where course.distance[index]>=0 {
                            for d in Heading.allCases {
                                if let j=course.target(index,d) {
                                    precondition(course.target(j,d.reverse)==index)
                                    precondition(abs(course.distance[index]-course.distance[j])<=1)
                                }
                            }
                        }
                        for _ in 0..<course.distance[course.start] {
                            guard let step=course.hint(run.position) else {fatalError("Route ended before the goal")}
                            precondition(run.move(step))
                        }
                        precondition(run.finished && run.steps==sample.level.validation.pathLength)
                        precondition(!run.move(.north))
                        checked+=1
                    }
                }
            }
            do {
                _=try Generated.make(mode:mode,width:limit+1,height:24,seed:0,density:100)
                fatalError("Unsupported width was accepted")
            } catch Issue.invalid {}
        }
        print("Verified \(checked) reproducible playable layouts")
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
