import Foundation

enum Heading:Int, CaseIterable {
    case north, east, south, west
    var dx:Int { self == .east ? 1 : self == .west ? -1 : 0 }
    var dy:Int { self == .south ? 1 : self == .north ? -1 : 0 }
    var reverse:Self { Self(rawValue:(rawValue+2)%4)! }
    var bit:UInt8 { 1 << rawValue }
}

// Use the elevation on each tile edge. A ramp has only two traversable ends,
// and meeting it from the side or an adjacent cliff must never be a shortcut.
struct Course {
    let width,height,start,goal:Int
    let tiles:[Character]
    let altitude:[Int]
    let exits:[UInt8]
    let distance:[Int]
    let pickups:Int
    let ramps:[Int:Heading]

    init(_ map:Floorplan) throws {
        let w=map.width,h=map.height
        guard (1...128).contains(w),(1...128).contains(h),map.validation.ok,map.validation.goalReachable,
              map.grid.count==h,map.grid.allSatisfy({$0.utf8.count==w && $0.allSatisfy{" #./SGEP^D~".contains($0)}})
        else { throw Issue.invalid }
        let grid=Array(map.grid.joined())
        let starts=grid.indices.filter{grid[$0]=="S"},goals=grid.indices.filter{grid[$0]=="G"}
        guard grid.count==w*h,starts.count==1,goals.count==1 else { throw Issue.invalid }
        let start=starts[0],goal=goals[0]
        var levels=Array(repeating:0,count:w*h)
        if let heights=map.heights {
            guard heights.count==h,heights.allSatisfy({$0.utf8.count==w && $0.utf8.allSatisfy{(48...57).contains($0)}})
            else { throw Issue.invalid }
            levels=heights.joined().utf8.map{Int($0)-48}
        }
        var slopes=[Int:Heading]()
        let compass:[String:Heading]=["n":.north,"s":.south,"e":.east,"w":.west]
        for r in map.ramps ?? [] {
            guard map.heights != nil,(0..<w).contains(r.x),(0..<h).contains(r.y),(0...9).contains(r.from),
                  let dir=compass[r.dir] else { throw Issue.invalid }
            let i=r.y*w+r.x
            guard grid[i]=="/",slopes[i]==nil else { throw Issue.invalid }
            slopes[i]=dir
            levels[i]=r.from
        }
        guard slopes.count==grid.filter({$0=="/"}).count else { throw Issue.invalid }
        func edge(_ i:Int,_ dir:Heading)->Int? {
            guard let ramp=slopes[i] else { return levels[i] }
            if dir==ramp { return levels[i]+1 }
            return dir==ramp.reverse ? levels[i] : nil
        }
        let floor=grid.map{"./SGEP^D".contains($0)}
        var connections=Array(repeating:UInt8(0),count:w*h)
        for i in grid.indices where floor[i] {
            for dir in [Heading.south,.east] {
                let j=i+dir.dy*w+dir.dx
                guard i%w+dir.dx<w,j<grid.count,floor[j],
                      let a=edge(i,dir),edge(j,dir.reverse)==a else { continue }
                if let u=slopes[i],let v=slopes[j],u != v {continue}
                connections[i] |= dir.bit
                connections[j] |= dir.reverse.bit
            }
        }
        var steps=Array(repeating:-1,count:w*h)
        var queue=[goal],index=0
        steps[goal]=0
        while index<queue.count {
            let i=queue[index]
            index+=1
            for dir in Heading.allCases where connections[i] & dir.bit != 0 {
                let j=i+dir.dx+dir.dy*w
                if steps[j]<0 {
                    steps[j]=steps[i]+1
                    queue.append(j)
                }
            }
        }
        guard steps[start]>0,steps[start]==map.validation.pathLength,
              grid.indices.allSatisfy({ !"EP^".contains(grid[$0]) || steps[$0]>=0 }) else { throw Issue.invalid }
        self.start=start;self.goal=goal;width=w;height=h;tiles=grid;exits=connections
        altitude=levels;distance=steps;ramps=slopes;pickups=grid.filter{$0=="P"}.count
    }

    func target(_ i:Int,_ direction:Heading)->Int? {
        guard exits.indices.contains(i),exits[i] & direction.bit != 0 else { return nil }
        return i+direction.dx+direction.dy*width
    }
    func hint(_ i:Int)->Heading? {
        Heading.allCases.first {
            guard let j=target(i,$0) else { return false }
            return distance[j]>=0 && distance[j]<distance[i]
        }
    }
}

struct Playthrough {
    let course:Course
    private(set) var position:Int
    private(set) var steps=0
    private(set) var visited:Set<Int>
    private(set) var found=0
    private(set) var encounters=0
    var finished:Bool { position==course.goal }
    init(_ course:Course) {
        self.course=course
        position=course.start
        visited=[course.start]
    }
    @discardableResult mutating func move(_ direction:Heading)->Bool {
        guard !finished,let target=course.target(position,direction) else { return false }
        position=target
        steps+=1
        if visited.insert(position).inserted {
            if course.tiles[position]=="P" { found+=1 }
            if "E^".contains(course.tiles[position]) { encounters+=1 }
        }
        return true
    }
}
