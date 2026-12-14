import SwiftUI
import UniformTypeIdentifiers

struct LayoutFile:FileDocument {
    static let readableContentTypes:[UTType]=[.json]
    var bytes:Data
    init(_ data:Data){bytes=data}
    init(configuration:ReadConfiguration) throws {
        guard let data=configuration.file.regularFileContents else { throw Issue.invalid }
        bytes=data
    }
    func fileWrapper(configuration:WriteConfiguration) throws -> FileWrapper { FileWrapper(regularFileWithContents:bytes) }
}

struct LevelLab:View {
    @EnvironmentObject var s:Studio
    @AppStorage("board.seed") var seed="42"
    @AppStorage("board.mode") var mode=0
    @AppStorage("board.width") var width=48
    @AppStorage("board.height") var height=32
    @AppStorage("board.density") var density=100.0
    @State private var result:Generated?
    @State private var working=false
    @State private var exporting=false
    @State private var message:String?
    @State private var sending=false
    @State private var markers=true
    @State private var madeWith=""
    #if DEBUG && targetEnvironment(simulator)
    @State private var verifyRoute=false
    #endif
    var sideLimit:Int { Generated.sideLimit(mode:mode) }
    func limitSize() {
        width=min(width,sideLimit)
        height=min(height,sideLimit)
    }
    var settings:String { "\(mode)/\(width)/\(height)/\(seed)/\(density)" }
    var body:some View {
        ScrollView {
            VStack(alignment:.leading,spacing:18){
                Picker("Type",selection:$mode){
                    Text("Rooms").tag(0); Text("Cave").tag(1); Text("Dungeon").tag(2); Text("Graybox").tag(3)
                }.pickerStyle(.segmented).disabled(working)
                    .onChange(of:mode) { _,_ in limitSize();build() }
                if mode==2 {
                    Text("Dungeons support up to 64 tiles per side.").font(.footnote).foregroundStyle(.secondary)
                }
                if let map=result?.level {
                    BoardMap(map:map,markers:markers)
                        .overlay { if working { ProgressView().padding().background(.ultraThinMaterial,in:Circle()) } }
                    HStack {
                        Metric(number:map.rooms.count,title:"Rooms",accent:.signal)
                        Spacer()
                        Metric(number:map.validation.pathLength ?? 0,title:"Path length",accent:.white)
                        Spacer()
                        Metric(number:map.validation.floorCells,title:"Floor tiles",accent:.white)
                        Spacer()
                        Button {markers.toggle()} label:{ Image(systemName:markers ? "eye.fill" : "eye.slash") }
                            .accessibilityLabel("Toggle markers").buttonStyle(.bordered)
                    }
                    if markers {
                        HStack {
                            Key(title:"Start",color:.white);Key(title:"Goal",color:.yellow)
                            Key(title:"Enemy",color:.pink);Key(title:"Pickup",color:.cyan)
                        }
                    }
                } else {
                    Blueprint().frame(height:164)
                }
                VStack(spacing:14) {
                    HStack {
                        Text("Seed")
                        TextField("Seed",text:$seed).keyboardType(.numberPad).monospacedDigit().multilineTextAlignment(.trailing)
                        Button { seed=String(Int.random(in:0...2147483647));build() } label:{ Image(systemName:"dice.fill") }
                            .accessibilityLabel("Roll a new seed").disabled(working)
                    }
                    Stepper("Width   \(width)",value:$width,in:24...sideLimit,step:4)
                    Stepper("Height   \(height)",value:$height,in:24...sideLimit,step:4)
                    HStack {
                        Text("Enemies")
                        Slider(value:$density,in:0...200,step:10)
                        Text("\(Int(density))%").font(.callout.monospacedDigit()).frame(width:54,alignment:.trailing)
                    }
                    Button { build() } label:{
                        Label(working ? "Generating…" : "Generate on device",systemImage:"cpu").frame(maxWidth:.infinity)
                    }.buttonStyle(.borderedProminent).controlSize(.large).foregroundStyle(Color.ink).disabled(working)
                }.padding().background(Color.panel,in:RoundedRectangle(cornerRadius:20))
                if let result,settings==madeWith {
                    PlaytestLink(map:result.level)
                    HStack{
                        Button { exporting=true } label:{Label("Export JSON",systemImage:"square.and.arrow.up")}
                        if s.paired {
                            Spacer()
                            Button { sending=true } label:{ Label("Add to project",systemImage:"folder.badge.plus") }
                                .disabled(working || s.space==nil)
                        }
                    }.buttonStyle(.bordered)
                    Text(result.name).font(.caption.monospaced()).foregroundStyle(.secondary)
                } else if result != nil { Text("Generate again to apply the new settings.").font(.footnote).foregroundStyle(.secondary) }
                if let message { Text(message).font(.callout).foregroundStyle(Color.signal) }
            }.padding(20)
        }
        .scrollDismissesKeyboard(.immediately).background(Color.ink)
        .navigationTitle("Level builder").navigationBarTitleDisplayMode(.inline)
        .onAppear { limitSize();if result==nil && !working {build()} }
        #if DEBUG && targetEnvironment(simulator)
        .navigationDestination(isPresented:$verifyRoute) {
            if let map=result?.level { Playtest(map:map) }
        }
        #endif
        .fileExporter(isPresented:$exporting,document:result.map{LayoutFile($0.bytes)},contentType:.json,
                      defaultFilename:result?.name ?? "Layout.level.json") { response in
            if case .failure(let e)=response {message=e.localizedDescription}
        }
        .confirmationDialog("Add verified layout to Assets/_Project/Levels in \(s.workspaceName)?",isPresented:$sending) {
            Button("Publish checkpoint") { publish() }
        }
    }
    func build(){
        guard !working,let n=Int(seed),(0...2147483647).contains(n) else {
            message="Choose a seed from 0 to 2147483647.";return
        }
        let config=settings,kind=mode,w=width,h=height,d=Int(density)
        working=true;message=nil
        Task {
            defer {working=false}
            do {
                result=try await Task.detached(priority:.userInitiated){
                    try Generated.make(mode:kind,width:w,height:h,seed:n,density:d)
                }.value
                madeWith=config
                #if DEBUG && targetEnvironment(simulator)
                if ProcessInfo.processInfo.arguments.contains("--verify-offline"),let result {
                    let url=URL.documentsDirectory.appending(path:"verified-layout.json")
                    try result.bytes.write(to:url,options:.atomic)
                    verifyRoute=ProcessInfo.processInfo.arguments.contains("--verify-route")
                }
                #endif
            } catch {message="No valid route for this combination. Try a different seed or size."}
        }
    }
    func publish(){
        guard let space=s.space,let result,settings==madeWith,!working else {return}
        working=true
        Task {
            defer {working=false}
            do {
                let updated=try await s.write(in:space) { try await $0.addLayout(result.bytes,in:space) }
                message="Layout is in checkpoint \(updated.head.revision)."
            } catch { message=error.localizedDescription }
        }
    }
}
private struct Key:View {
    var title:String
    var color:Color
    var body:some View {
        HStack(spacing:4) { Circle().fill(color).frame(width:7,height:7);Text(title).font(.caption2) }
    }
}
struct BoardMap:View {
    let map:Floorplan
    let markers:Bool
    func color(_ c:Character)->Color {
        if c=="#" { return Color(red:0.20,green:0.27,blue:0.34) }
        if markers {
            switch c {
            case "S":return .white
            case "G":return .yellow
            case "E":return .pink
            case "P":return .cyan
            case "^":return .orange
            case "/":return .purple
            default:break
            }
        }
        return .signal.opacity(0.58)
    }
    var body:some View {
        Canvas { context,size in
            let tile=min(size.width/CGFloat(map.width),size.height/CGFloat(map.height))
            let left=(size.width-CGFloat(map.width)*tile)/2
            let top=(size.height-CGFloat(map.height)*tile)/2
            for (y,row) in map.grid.enumerated() {
                for (x,c) in row.enumerated() where c != " " {
                    let box=CGRect(x:left+CGFloat(x)*tile,y:top+CGFloat(y)*tile,width:tile*0.95,height:tile*0.95)
                    let shape=markers && "SGEP".contains(c) ? Path(ellipseIn:box) : Path(box)
                    context.fill(shape,with:.color(color(c)))
                }
            }
        }.frame(height:230).background(Color.panel,in:RoundedRectangle(cornerRadius:16)).clipShape(RoundedRectangle(cornerRadius:16))
            .accessibilityLabel("Verified \(map.kind) layout, \(map.width) by \(map.height), seed \(map.seed)")
    }
}
