import SwiftUI

extension Heading {
    var name:String {
        switch self {
        case .north:return "up"
        case .east:return "right"
        case .south:return "down"
        case .west:return "left"
        }
    }
}

struct PlaytestLink:View {
    let map:Floorplan
    var body:some View {
        NavigationLink {
            Playtest(map:map)
        } label:{
            Label("Playtest route",systemImage:"gamecontroller.fill").frame(maxWidth:.infinity)
        }.buttonStyle(.bordered).controlSize(.large)
    }
}

struct Playtest:View {
    let map:Floorplan
    @State private var course:Course?
    @State private var invalid=false
    var body:some View {
        Group {
            if let course { RunView(run:Playthrough(course)) }
            else if invalid {
                ContentUnavailableView("Cannot play this layout",systemImage:"map",
                    description:Text("The tiles and route could not be verified. Generate a new layout."))
            } else { ProgressView("Checking connections…") }
        }
        .navigationTitle("Playtest")
        .task {
            guard course==nil else { return }
            do { course=try Course(map) } catch { invalid=true }
        }
    }
}

private struct RunView:View {
    @State var run:Playthrough
    @State private var hint=false
    @State private var wide=false
    @State private var auto=false
    @Environment(\.scenePhase) var phase

    private var info:String {
        if run.finished {
            let extra=run.steps-run.course.distance[run.course.start]
            return extra==0 ? "Goal reached on the shortest route!" : "Goal reached · \(extra) extra steps"
        }
        switch run.course.tiles[run.position] {
        case "P": return "Pickup found"
        case "E": return "Enemy marker"
        case "^": return "Hazard marker"
        case "/": return "Ramp · uphill " + (run.course.ramps[run.position]?.name ?? "")
        case "D": return "Doorway"
        default: return "\(run.course.distance[run.position]) steps to goal"
        }
    }
    var body:some View {
        ScrollView {
            VStack(spacing:14) {
                HStack {
                    Metric(number:run.steps,title:"Steps",accent:.white)
                    Spacer()
                    Metric(number:run.found,title:"Pickups of \(run.course.pickups)",accent:.cyan)
                    Spacer()
                    Metric(number:run.encounters,title:"Risks seen",accent:.pink)
                }
                RouteCanvas(run:run,wide:wide,hint:hint)
                    .frame(maxWidth:410).aspectRatio(1,contentMode:.fit)
                    .contentShape(Rectangle())
                    .highPriorityGesture(DragGesture(minimumDistance:14).onEnded { drag in
                        let dx=drag.translation.width,dy=drag.translation.height
                        step(abs(dx)>abs(dy) ? (dx>0 ? .east : .west) : (dy>0 ? .south : .north))
                    })
                Text(info).font(.headline).foregroundStyle(run.finished ? Color.yellow : Color.signal)
                    .accessibilityAddTraits(.updatesFrequently)
                HStack(spacing:8) {
                    Button {wide.toggle()} label:{Image(systemName:wide ? "plus.magnifyingglass" : "minus.magnifyingglass")}
                        .accessibilityLabel(wide ? "Show close view" : "Show entire level")
                    Button {hint.toggle()} label:{Label("Hint",systemImage:hint ? "lightbulb.fill" : "lightbulb")}
                    Button {auto.toggle()} label:{Label(auto ? "Pause" : "Walk",systemImage:auto ? "pause.fill" : "play.fill")}
                        .disabled(run.finished)
                }.buttonStyle(.bordered).controlSize(.large)
                if !run.finished {
                    Grid(horizontalSpacing:8,verticalSpacing:6) {
                        GridRow { Color.clear.gridCellUnsizedAxes([.horizontal,.vertical]);arrow(.north) }
                        GridRow { arrow(.west);arrow(.south);arrow(.east) }
                    }
                }
                Text("Swipe the map or hold an arrow. Walk follows the shortest route. Pink marks enemies and orange marks hazards. Both count once per tile.")
                    .font(.footnote).foregroundStyle(.secondary).fixedSize(horizontal:false,vertical:true)
                Button("Restart route") { auto=false;run=Playthrough(run.course) }
            }.padding(.horizontal,18).padding(.vertical,12)
        }.background(Color.ink)
        #if DEBUG && targetEnvironment(simulator)
        .onAppear {
            if ProcessInfo.processInfo.arguments.contains("--verify-route") { hint=true;auto=true }
        }
        .onChange(of:run.finished) { _,done in
            guard done,ProcessInfo.processInfo.arguments.contains("--verify-route") else { return }
            let stats=["steps":run.steps,"position":run.position,"goal":run.course.goal,"start":run.course.start]
            let url=URL.documentsDirectory.appending(path:"verified-route.json")
            try? JSONEncoder().encode(stats).write(to:url,options:.atomic)
        }
        #endif
        .task(id:auto) {
            while auto && !Task.isCancelled && !run.finished {
                do { try await Task.sleep(for:.milliseconds(130)) } catch { return }
                guard auto,!Task.isCancelled,let dir=run.course.hint(run.position) else { return }
                run.move(dir)
                if run.finished { auto=false }
            }
        }
        .onChange(of:phase) { _,state in if state != .active { auto=false } }
        .onDisappear {auto=false}
    }
    private func step(_ dir:Heading) {
        auto=false
        run.move(dir)
    }
    private func arrow(_ dir:Heading)->some View {
        Button {step(dir)} label:{
            Image(systemName:"arrow."+dir.name).font(.title3.bold()).frame(width:46,height:30)
        }.buttonStyle(.borderedProminent).foregroundStyle(Color.ink)
            .buttonRepeatBehavior(.enabled).accessibilityLabel("Move "+dir.name)
            .disabled(run.course.target(run.position,dir)==nil)
    }
}

private struct RouteCanvas:View {
    let run:Playthrough
    let wide,hint:Bool
    var body:some View {
        Canvas { context,size in
            let course=run.course,w=course.width,h=course.height
            let cols=wide ? w : min(13,w),rows=wide ? h : min(13,h)
            let x0=max(0,min(w-cols,run.position%w-cols/2)),y0=max(0,min(h-rows,run.position/w-rows/2))
            let side=min(size.width/CGFloat(cols),size.height/CGFloat(rows))
            let offsetX=(size.width-side*CGFloat(cols))*0.5
            let offsetY=(size.height-side*CGFloat(rows))*0.5
            func rect(_ i:Int)->CGRect {
                CGRect(x:offsetX+side*CGFloat(i%w-x0),y:offsetY+side*CGFloat(i/w-y0),width:side,height:side)
            }
            for y in y0..<(y0+rows) {
                for x in x0..<(x0+cols) {
                    let i=y*w+x,box=rect(i),c=course.tiles[i]
                    if c==" " { continue }
                    let color:Color
                    if c=="#" { color=Color(red:0.055,green:0.09,blue:0.125) }
                    else if c=="~" {color = .blue.opacity(0.58)}
                    else if run.visited.contains(i) {color=Color.signal.opacity(0.34)}
                    else {color=Color.white.opacity(0.12+0.06*Double(course.altitude[i]))}
                    context.fill(Path(box.insetBy(dx:side*0.018,dy:side*0.018)),with:.color(color))
                    if let dir=course.ramps[i],!wide {
                        let arrow=Image(systemName:"arrow."+dir.name).renderingMode(.template)
                        var symbol=context.resolve(arrow)
                        symbol.shading = .color(.purple)
                        context.draw(symbol,in:box.insetBy(dx:side*0.22,dy:side*0.22))
                    }
                    let marker:Color?
                    switch c {
                    case "S":marker = .white
                    case "G":marker = .yellow
                    case "P":marker = run.visited.contains(i) ? nil : .cyan
                    case "E":marker = .pink
                    case "^":marker = .orange
                    default: marker=nil
                    }
                    if let marker {
                        let pad=side*(c=="G" ? 0.09 : 0.25)
                        let inner=box.insetBy(dx:pad,dy:pad)
                        context.fill(c=="G" ? Path(inner) : Path(ellipseIn:inner),with:.color(marker))
                    }
                }
            }
            if hint {
                var cursor=run.position,line=Path()
                line.move(to:CGPoint(x:rect(cursor).midX,y:rect(cursor).midY))
                while let dir=course.hint(cursor),let j=course.target(cursor,dir) {
                    let box=rect(j)
                    line.addLine(to:CGPoint(x:box.midX,y:box.midY))
                    cursor=j
                }
                context.stroke(line,with:.color(.yellow.opacity(0.82)),style:StrokeStyle(lineWidth:max(1,side*0.12),lineCap:.round,lineJoin:.round))
            }
            let box=rect(run.position)
            let radius=max(side*0.38,4)
            let player=CGRect(x:box.midX-radius,y:box.midY-radius,width:radius*2,height:radius*2)
            context.fill(Path(ellipseIn:player),with:.color(.signal))
            context.stroke(Path(ellipseIn:player),with:.color(.ink),lineWidth:max(1,radius*0.18))
        }
        .background(Color.panel).clipShape(RoundedRectangle(cornerRadius:16))
        .accessibilityLabel("Column \(run.position%run.course.width+1), row \(run.position/run.course.width+1)")
        .accessibilityHint(hint ? "Next move " + (run.course.hint(run.position)?.name ?? "finished") : "Use the direction buttons below")
    }
}
