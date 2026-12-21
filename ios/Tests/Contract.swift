import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

// Also runnable on a Foundation-only host without CryptoKit or UIKit:
// swiftc -D MAGS_TRACE_TEST MAGS/Transport.swift Tests/Contract.swift -o trace-test
private func traceWire() {
    let base="https://account.invalid",id=UUID().uuidString.lowercased()
    let first=CompanionIntents(),second=CompanionIntents()
    func request(_ url:String,auth:Bool=true) -> URLRequest {
        var row=URLRequest(url:URL(string:url)!)
        if auth {row.setValue("Bearer fixture",forHTTPHeaderField:"Authorization")}
        return row
    }
    func fields(_ value:CompanionTrace)->[Substring] {
        var req=request(base+"/projects/demo/studio")
        value.attach(to:&req,accountAPI:base)
        let parts=req.value(forHTTPHeaderField:"traceparent")!.split(separator:"-")
        precondition(parts.count==4 && parts[0]=="00" && parts[3]=="00")
        precondition(parts[1].count==32 && parts[2].count==16)
        for part in [parts[1],parts[2]] {
            precondition(part.allSatisfy{"0123456789abcdef".contains($0)} && part.contains(where:{$0 != "0"}))
        }
        precondition(req.value(forHTTPHeaderField:"baggage")==nil && req.value(forHTTPHeaderField:"tracestate")==nil)
        precondition(req.value(forHTTPHeaderField:"Authorization")=="Bearer fixture")
        return parts
    }
    let trace=first.trace(id,scope:"project",target:"a"),parts=fields(trace)
    let retried=fields(first.trace(id,scope:"project",target:"a"))
    precondition(parts[1]==retried[1] && parts[2] != retried[2])
    precondition(parts[1] != id.replacingOccurrences(of:"-",with:""))
    for separate in [first.trace(id,scope:"project",target:"b"),first.trace(id,scope:"other",target:"a"),
                     second.trace(id,scope:"project",target:"a"),CompanionTrace()] {
        precondition(parts[1] != fields(separate)[1])
    }
    for _ in 0..<64 {_=first.trace(UUID().uuidString,scope:"project")}
    precondition(parts[1] != fields(first.trace(id,scope:"project",target:"a"))[1])
    for var outside in [request(base+"/oauth2/token"),request(base+"/credentials/test"),request(base+"/me"),
                        request(base+"/projects/demo/jobs",auth:false),request("http://account.invalid/projects/x"),
                        request(base+".invalid/projects/x"),request(base+"@other.invalid/projects/x"),
                        request("https://provider.invalid/v1/projects/x")] {
        trace.attach(to:&outside,accountAPI:base)
        precondition(outside.value(forHTTPHeaderField:"traceparent")==nil)
    }
    // Invoke the production delegate on an unstarted task. No connection.
    var outbound=request(base+"/projects/demo/repository")
    trace.attach(to:&outbound,accountAPI:base)
    let session=URLSession(configuration:.ephemeral)
    let task=session.dataTask(with:outbound)
    let redirect=HTTPURLResponse(url:outbound.url!,statusCode:307,httpVersion:nil,
                                 headerFields:["Location":"https://provider.invalid/upload"])!
    var followed=true
    NoRedirect().urlSession(session,task:task,willPerformHTTPRedirection:redirect,
                            newRequest:request("https://provider.invalid/upload")) {followed=$0 != nil}
    precondition(!followed)
    session.invalidateAndCancel()
    print("PASS • W3C first-hop format, retry spans, isolated sessions, bounded retention and redirect refusal")
}
#if MAGS_TRACE_TEST
@main struct TraceContract {
    static func main() {traceWire()}
}
#else

func check(_ condition:@autoclosure () throws -> Bool,_ message:String = #function) rethrows {
    if try !condition() {fatalError(message)}
}
private func checkpointReviewContract() throws {
    typealias Source = AgentCheckpointSource
    typealias Object = [String: Any]
    let feed = UUID().uuidString.lowercased(), session = UUID().uuidString.lowercased()
    let scope = try Workspace.scope(for: "pier"), account = Data("test-account".utf8).digest
    let snapshot = String(repeating: "a", count: 40), head = String(repeating: "b", count: 40)
    let base: Object = ["idea":"pier", "task":"light", "step":4, "state":"reviewed", "snapshot":snapshot,
                        "head":head, "parent":String(repeating:"c",count:40), "files":2, "reset":3, "thread":true]
    func bytes(_ rows: [Object]?, version: Int = 1, author: String? = nil, corrupt: Bool = false) throws -> Data {
        var project: Object = ["initialized":true, "bundleCommitted":true, "bridgeOnline":false, "mergeChecks":[]]
        if let rows { project["agentCheckpoints"] = ["v": version, "truncated":true, "items":rows] as Object }
        let raw = try JSONSerialization.data(withJSONObject:["v":1, "project":project] as Object)
        let digest = corrupt ? account : raw.digest
        let prefix = "{\"v\":1,\"captured\":900,\"feed\":\"\(author ?? feed)\",\"digest\":\"\(digest)\",\"reports\":"
        return Data(prefix.utf8) + raw + Data("}\n".utf8)
    }
    func device(_ id: String) throws -> DesktopDevice {
        let raw: Object = ["feed":feed, "label":"Mac", "online":true, "session":id, "age":2]
        return try JSONDecoder().decode(DesktopDevice.self,from:JSONSerialization.data(withJSONObject:raw))
    }
    let online = try device(session)
    let task: Object = ["id":"light", "title":"Glow", "role":"unity-systems", "status":"done", "attempts":0, "retries":0]
    func fixture(_ data: Data, duplicate: Bool = false, idea: String = "pier", neighbors: Bool = false) throws -> (Workspace, ReviewIndex) {
        let run: Object = ["id":idea, "updated":1, "gate":"approved", "title":"North Pier", "tasks":duplicate ? [task,task] : [task]]
        var runs = [run]
        if neighbors {
            var otherTask = task; otherTask["id"] = "other"
            runs[0]["tasks"] = [task,otherTask]
            var otherRun = run; otherRun["id"] = "other"
            runs.append(otherRun)
        }
        let raw = try JSONSerialization.data(withJSONObject:["v":1, "feed":feed, "items":runs] as Object)
        let activity = try JSONDecoder().decode(DesktopActivity.self, from:raw)
        let entry = Entry(path:"Docs/Studio/Desktop/\(feed).json",blob:.init(h:raw.digest,size:raw.count,parts:[raw.digest]))
        let report = Entry(path:"Docs/Studio/Reports/\(feed).json",blob:.init(h:data.digest,size:data.count,parts:[data.digest]))
        let manifest = Manifest(v:1,revision:3,parent:"",files:[entry,report])
        let pointer = Pointer(revision:3,digest:try JSONEncoder().encode(manifest).digest)
        return (Workspace(scope:scope,head:pointer,manifest:manifest),
                ReviewIndex(scope:scope,entries:[entry],cloud:[],desktop:[activity]))
    }
    func inspect(_ data: Data, duplicate: Bool = false) throws -> Source.Summary? {
        let (space, index) = try fixture(data, duplicate:duplicate)
        guard let source = Source(account:account,space:space,feed:feed,devices:[]) else { throw Issue.invalid }
        return try source.review(data,current:source,index:index,space:space)
    }
    func changed(_ field: String, _ value: Any) -> Object {
        var copy = base; copy[field] = value; return copy
    }
    // Use the producer's exact sample, including its original serialized bytes.
    let path = URL(fileURLWithPath:#filePath).deletingLastPathComponent()
        .appendingPathComponent("Fixtures/agent-checkpoints.json")
    let golden = try Data(contentsOf:path)
    let prefix = #"{"v":1,"project":{"initialized":true,"bundleCommitted":true,"bridgeOnline":false,"agentCheckpoints":"#
    let body = Data(prefix.utf8) + golden + Data("}}".utf8)
    let envelope = "{\"v\":1,\"captured\":900,\"feed\":\"\(feed)\",\"digest\":\"\(body.digest)\",\"reports\":"
    let wrapped = Data(envelope.utf8) + body + Data("}\n".utf8)
    let (goldenSpace, goldenIndex) = try fixture(wrapped,idea:"idea-0001-beacon")
    let goldenSource = Source(account:account,space:goldenSpace,feed:feed,devices:[])!
    let parsed = try goldenSource.review(wrapped,current:goldenSource,index:goldenIndex,space:goldenSpace)!
    check(!parsed.truncated && parsed.rows.count == 1 && parsed.unmatched == 0)
    let point = parsed.rows[0].point
    check(point.idea == "idea-0001-beacon" && point.task == "light" && point.step == 1)
    check(point.snapshot == String(repeating:"1",count:40) && point.state == .unavailable && point.head == nil)
    let unavailable: Object = ["idea":"pier","task":"light","step":1,"state":"unavailable","snapshot":head]
    var blocked = changed("state", "blocked"); blocked["step"] = 2
    var pending = changed("state", "unconfirmed"); pending["step"] = 3
    let data = try bytes([base, pending, blocked, unavailable, changed("task", "other"), changed("idea", "other")])
    let (space, index) = try fixture(data)
    let source = Source(account:account,space:space,feed:feed,devices:[online],idea:"pier",task:"light")!
    let summary = try source.review(data,current:source,index:index,space:space)!
    check(summary.rows.map(\.point.state) == [.reviewed,.unconfirmed,.blocked,.unavailable])
    check(summary.truncated && summary.captured == 900 && summary.digest.isDigest && summary.unmatched == 0)
    check(summary.rows[0].title == "Glow" && summary.rows[0].point.snapshot == snapshot && summary.rows[0].point.head == head)
    check(summary.rows[0].point.files == 2 && summary.rows[0].point.reset == 3 && summary.rows[0].point.thread == true)
    try check(inspect(data)?.unmatched == 2)
    try check(inspect(data,duplicate:true)?.rows.isEmpty == true)
    try check(inspect(bytes(nil)) == nil)
    try check(inspect(bytes([]))?.rows.isEmpty == true)
    let different = try device(UUID().uuidString.lowercased())
    // Same title, step and saved commit in two workflows and two distinct
    // tasks. Walk only this task, in step order, across a missing step.
    let mixed = try bytes([base, unavailable, changed("task","other"), pending, changed("idea","other")])
    let (browsing, available) = try fixture(mixed, neighbors:true)
    let all = Source(account:account,space:browsing,feed:feed,devices:[online])!
    let list = try all.review(mixed,current:all,index:available,space:browsing)!
    check(list.rows.count == 5 && list.rows[2].title == list.rows[0].title)
    let newest = list.selection(list.rows[0])
    let latest = list.history(newest)!
    check(latest.count == 3 && latest.later == nil)
    let middle = list.history(latest.earlier!)!
    check(middle.current.point.step == 3 && middle.later == newest)
    let oldest = list.history(middle.earlier!)!
    check(oldest.current.point.step == 1 && oldest.earlier == nil && oldest.later == latest.earlier)
    check(list.rows[0].point.step == 4 && list.rows[1].point.step == 1)
    check(list.history(list.selection(list.rows[2]))?.count == 1)
    check(list.history(list.selection(list.rows[4]))?.count == 1)
    let newSession = Source(account:account,space:browsing,feed:feed,devices:[different])!
    let otherVisit = try newSession.review(mixed,current:newSession,index:available,space:browsing)!
    check(otherVisit.digest == list.digest && otherVisit.history(newest) == nil)
    check(list.history(.init(source:all,digest:account,id:newest.id)) == nil)
    check(list.history(.init(source:all,digest:list.digest,id:"pier/light/4/"+head)) == nil)
    print("PASS • task history navigation keeps the original desktop, exact snapshot, gaps and workflow boundary")
    let other = Data("other-account".utf8).digest
    let newSpace = Workspace(scope:try Workspace.scope(for:"other-project"),head:space.head,manifest:space.manifest)
    let nextSpace = Workspace(scope:scope,head:.init(revision:3,digest:other),manifest:space.manifest)
    let (newReport, _) = try fixture(bytes([changed("snapshot", head)]))
    for current in [
        Source(account:other,space:space,feed:feed,devices:[online],idea:"pier",task:"light"),
        Source(account:account,space:newSpace,feed:feed,devices:[online],idea:"pier",task:"light"),
        Source(account:account,space:nextSpace,feed:feed,devices:[online],idea:"pier",task:"light"),
        Source(account:account,space:newReport,feed:feed,devices:[online],idea:"pier",task:"light"),
        Source(account:account,space:space,feed:feed,devices:[different],idea:"pier",task:"light"),
        Source(account:account,space:space,feed:feed,devices:[],idea:"pier",task:"light"),
        Source(account:account,space:space,feed:feed,devices:[online],idea:"pier",task:"other"),
        Source(account:account,space:space,feed:feed,devices:[online],idea:"other",task:"light"),
        nil
    ] {
        rejects { _ = try source.review(data,current:current,index:index,space:space) }
    }
    check(Source(account:account,space:space,feed:session,devices:[online]) == nil)
    check(Source(account:account,space:space,feed:feed,devices:[online,online]) == nil)
    check(Source(account:account,space:space,feed:feed,devices:[],task:"light") == nil)
    rejects { _ = try source.review(bytes([changed("snapshot",head)]),current:source,index:index,space:space) }
    rejects { _ = try inspect(bytes([base],author:session)) }
    rejects { _ = try inspect(bytes([base],corrupt:true)) }
    rejects { _ = try inspect(bytes([base],version:2)) }
    rejects { _ = try inspect(bytes([base,changed("snapshot",head)])) }
    rejects { _ = try inspect(bytes((1...41).map{changed("step",$0)})) }
    try check(inspect(bytes([changed("files",512)]))?.rows.first?.point.files == 512)
    for key in ["snapshot","head","parent"] {
        for oid in [String(repeating:"0",count:40),String(repeating:"F",count:40),String(repeating:"1",count:41)] {
            rejects { _ = try inspect(bytes([changed(key,oid)])) }
        }
    }
    for bad in [changed("files",513),changed("idea","../wrong"),changed("task","a/b"),changed("state","live"),changed("step",0),
                changed("snapshot","short"),changed("files",-1),changed("reset",0),changed("head",""),
                changed("parent",NSNull()),changed("thread",NSNull()),changed("state","unavailable")] {
        rejects { _ = try inspect(bytes([bad])) }
    }
    // An independent merge report still decodes even when only this projection is unsupported.
    try check(DesktopReport.decode(bytes([changed("step",0)]),feed:feed).reports.project?.mergeChecks?.isEmpty == true)
    print("PASS • historical agent comparisons, exact task and report, session loss, ambiguous IDs and legacy fallback")
}
private func mergePreviewContract() throws {
    // Canonical Git blob IDs computed independently with git hash-object --stdin.
    let old = Data("icon".utf8), new = Data("Icon".utf8), bigger = Data("Glowing".utf8)
    let before = "08cc841d2410caad3e19ec07085f839ed977e86d"
    let after = "7e76bda4bf6ec041ef13aaf450f03782c45e6a16"
    let version = "version https://git-lfs.github.com/spec/v1"
    let added = "--- /dev/null\n+++ b/file1\n@@ -0,0 +1,3 @@\n+\(version)\n+oid sha256:\(new.digest)\n+size 4\n"
    let context = "--- a/file0\n+++ b/file1\n@@ -1,3 +1,3 @@\n \(version)\n-oid sha256:\(old.digest)\n"
    let modified = context + "+oid sha256:\(new.digest)\n size 4\n"
    func file(_ patch:String, blob:String?=nil, count:Int=126, isNew:Bool=false) -> MacMerge.Change {
        MacMerge.Change(path:"Assets/Icon.png",status:isNew ? "added":"modified",before:isNew ? nil:before,
                        after:blob ?? after,bytes:count,insertions:isNew ? 3:1,deletions:isNew ? 0:1,patch:patch,binary:false)
    }
    for entry in [file(added,isNew:true),file(modified)] {
        check(entry.valid && entry.previewSize==4 && entry.lfsPointer?.hash==new.digest)
        check(entry.allowsPreview(hash:new.digest,size:4) && entry.matches(new))
        check(entry.previewIssue(hash:new.digest,size:4)==nil)
        check(entry.previewIssue(hash:old.digest,size:4) == .lfsHash)
        check(entry.previewIssue(hash:new.digest,size:5) == .lfsSize)
        check(entry.previewIssue(hash:"",size:4) == .unverified)
        check(!entry.allowsPreview(hash:old.digest,size:4) && !entry.matches(old))
        check(!entry.allowsPreview(hash:new.digest,size:5) && !entry.matches(new+Data([0])))
    }
    let replacement = file(context+"-size 4\n+oid sha256:\(bigger.digest)\n+size 7\n",
                           blob:"1f249ffd747b04249b318e5ee2fcdab73d6f3fcf")
    check(replacement.previewSize==7 && replacement.matches(bigger) && !replacement.matches(new))
    let wrongSize=file(added.replacingOccurrences(of:"size 4",with:"size 5"),blob:"fbbe54abf591291b59216d6045b5555938f039ee")
    check(wrongSize.previewSize==5 && !wrongSize.allowsPreview(hash:new.digest,size:4) && !wrongSize.matches(new))
    let large=file(added.replacingOccurrences(of:"size 4",with:"size 268435457"),blob:"11218a6d606d22d897d5f871bb8439dc1b998201",count:134)
    check(large.previewSize==268435457 && !large.allowsPreview(hash:new.digest,size:268435457))
    // A real 126-byte regular document can contain +version and +oid.
    // Its Git ID is correct for that document, which must stay text-only.
    let example=file(added.replacingOccurrences(of:"size 4",with:"text 4"),
                     blob:"699458b0d97e237d366ca4d537d2eed4099096f0",isNew:true)
    check(example.valid && example.previewSize==nil && !example.matches(new))
    for bad in [file(added,blob:before,isNew:true),file(added,count:127),file(added+"+another line\n"),
                file(added+added),file(added+"\\ No newline at end of file\n"),
                file(String(added.dropLast())),file(added.replacingOccurrences(of:"+1,3",with:"+7,3")),
                file(added.replacingOccurrences(of:"size 4",with:"size 04")),
                file(modified.replacingOccurrences(of:new.digest,with:old.digest)),
                file(added.replacingOccurrences(of:"+"+version,with:"+example\n+"+version))] {
        check(bad.previewIssue(hash:new.digest,size:4) == .unverified)
        check(bad.previewSize==nil && !bad.allowsPreview(hash:new.digest,size:4) && !bad.matches(new))
    }
    let zero = String(repeating:"0",count:40)
    check(!file(added,blob:zero,isNew:true).valid)
    print("PASS • merge previews bind added and modified Git LFS pointers, object sizes and hashes to exact Git blobs")
}
func rejects(_ block:() throws -> Void) {
    do { try block(); fatalError("Accepted invalid data") } catch {}
}
@main struct Contract {
    static func main() async throws {
        traceWire()
        try await authenticatedTraces()
        try await actionConflicts()
        let aws = Profile.awsAccount
        try check(aws.checked() == aws)
        rejects { _ = try Profile(api: aws.api, origin: aws.origin, clientId: "untrusted", commit: aws.commit).checked() }
        rejects { _ = try Profile(api: aws.api, origin: aws.origin, clientId: aws.clientId, commit: aws.commit, project: "staging").checked() }
        let aProject=try Profile.accountProject(UUID().uuidString.lowercased())
        let anotherProject=try Profile.accountProject(UUID().uuidString.lowercased())
        try check(aProject.checked()==aProject && aProject.commit != anotherProject.commit && aProject.namespace != anotherProject.namespace)
        rejects { _ = try Profile.accountProject("../other-project") }
        rejects { _ = try Profile(api:aws.api,origin:aws.origin,clientId:aws.clientId,commit:anotherProject.commit,project:aProject.projectID).checked() }
        print("PASS • AWS identity and workspace binding require the exact account profile")
        var inbox=DeviceInbox.Cache()
        let stamp=Int64(Date().timeIntervalSince1970*1000)
        let firstEvent=ActivityNotice(seq:7,kind:"started",source:"cloud",job:"one",created:stamp)
        try inbox.apply(.init(items:[firstEvent],more:false,reset:false,through:7))
        rejects {try inbox.apply(.init(items:[firstEvent],more:false,reset:false,through:7))}
        check(inbox.through==7 && inbox.items.count==1)
        try inbox.apply(.init(items:[],more:false,reset:true,through:0))
        check(inbox.items.isEmpty && inbox.through==0)
        print("PASS • durable phone inbox rejects duplicate cursors and recovers a restored feed")
        let page=Data(#"{"feed":"f","page":0,"through":2,"events":[{"idea":"a","seq":1,"kind":"task","state":"running","at":1},{"idea":"a","seq":2,"kind":"task","state":"failed","at":2}]}"#.utf8)
        try check(ActivityPage.verified(page,digest:page.digest,feed:"f",page:0,through:2).events.count==2)
        rejects {_ = try ActivityPage.verified(page,digest:page.digest,feed:"another",page:0,through:2)}
        rejects {_ = try ActivityPage.verified(page,digest:page.digest,feed:"f",page:0,through:3)}
        rejects {_ = try ActivityPage.verified(page,digest:"corrupt",feed:"f",page:0,through:2)}
        try mergePreviewContract()
        var waitingRun=try JSONDecoder().decode(DesktopActivity.Run.self,from:Data(#"{"id":"a","title":"Test","gate":"drafting","updated":1,"usageRetryAt":1797455478427,"tasks":[]}"#.utf8))
        check(waitingRun.stateLabel=="Waiting for Codex" && waitingRun.queueExplanation?.contains("automatically")==true)
        waitingRun.manualPause=true
        check(waitingRun.stateLabel=="Paused" && waitingRun.queueExplanation==nil)
        let savedRun=try JSONDecoder().decode(DesktopActivity.Run.self,from:Data(#"{"id":"a","title":"Test","gate":"cancelled","updated":1,"unconfirmedRequests":1,"tasks":[{"id":"build","role":"unity-systems","title":"Build","status":"done","attempts":1,"retries":0,"execution":{"base":"aaaaaaaaaa","output":"bbbbbbbbbb","inputs":["cccccccccc"],"paths":2,"assets":1,"runs":["Compile","EditMode"]}}]}"#.utf8))
        check(savedRun.stateLabel=="Cancelled" && savedRun.unconfirmedRequests==1)
        check(savedRun.tasks.first?.execution?.runs==["Compile","EditMode"] && savedRun.tasks.first?.execution?.inputs==["cccccccccc"])
        let projection=try JSONDecoder().decode(DesktopActivity.self,from:Data(#"{"v":1,"feed":"desk","cursor":922,"items":[{"id":"a","title":"Demo","gate":"approved","updated":1234,"tasks":[{"id":"preview","title":"Preview","role":"animation-rigging","status":"pending","attempts":0,"retries":0,"waitReason":"Ready · waiting for an agent"}],"transitions":[{"seq":922,"kind":"task","state":"pending","at":1234,"task":"preview"}]}]}"#.utf8))
        check(projection.cursor==922 && projection.items.first?.transitions?.first?.task=="preview")
        check(projection.items.first?.stateLabel=="Waiting for an agent" && projection.items.first?.queueExplanation=="Ready · waiting for an agent")
        let dependent=try JSONDecoder().decode(DesktopActivity.Run.self,from:Data(##"{"id":"a","title":"Test","gate":"approved","updated":3,"tasks":[{"id":"child","title":"Child","role":"unity-systems","attempts":0,"retries":0,"status":"pending","waitReason":"Waiting for entry"},{"id":"entry","role":"unity-systems","title":"Entry","status":"pending","attempts":1,"retries":0,"waitReason":"Waiting for #32/define-contract, #33/core-facts"}]}"##.utf8))
        check(dependent.stateLabel=="Waiting for dependencies" && dependent.queueExplanation=="Waiting for #32/define-contract, #33/core-facts" && !dependent.failed && !dependent.canRetry)
        let planning=try JSONDecoder().decode(DesktopActivity.Run.self,from:Data(#"{"id":"a","title":"Test","gate":"planning-failed","updated":1,"tasks":[],"planningFailure":"File limit reached"}"#.utf8))
        check(planning.failed && !planning.canRetry && planning.stateLabel=="Planning failed" && planning.planningFailure=="File limit reached")
        let retry=try JSONDecoder().decode(DesktopActivity.Run.self,from:Data(#"{"id":"a","title":"Test","gate":"drafting","updated":2,"tasks":[],"retryingPlan":true}"#.utf8))
        check(!retry.failed && !retry.canRetry && retry.stateLabel=="Retrying plan")
        do {
            let test=URL(fileURLWithPath:#filePath).deletingLastPathComponent()
            let source=test.appendingPathComponent("../../crates/gamedev-studio/src/app/editor/tool-map.tsv").standardizedFileURL
            let text=try String(contentsOf:source,encoding:.utf8)
            let index=try StudioPanel.read(text)
            check(index.count==66 && Set(index.flatMap(\.tools)).count==191)
            check(index.first{$0.id=="scene-dressing"}?.matches("dressing_apply")==true)
            check(index.first{$0.id=="review"}?.title=="Asset Review")
            rejects{_=try StudioPanel.read(text+"\n"+String(text.split(separator:"\n")[1]))}
            rejects{_=try StudioPanel.read(text.replacingOccurrences(of:"workspace backlog",with:"bad-link backlog"))}
            for panel in index {
                for tool in panel.tools {
                    let request=panel.brief(goal:"Make the dock visible",tool:tool)
                    check(request?.contains(tool)==true && request?.contains(panel.canvas)==true)
                }
                check(panel.brief(goal:"",tool:nil)==nil && panel.brief(goal:"approve feature a",tool:nil)==nil)
                check(panel.brief(goal:"Test",tool:"unmapped_call")==nil)
                check(panel.brief(goal:String(repeating:"🪐",count:2100),tool:nil)==nil)
            }
            let lighting=index.first{$0.id=="lighting"}!
            check(lighting.suggests("Assets/Shore.UNITY") && !lighting.suggests("Assets/chime.wav"))
            check(index.first{$0.id=="music"}?.suggests("Assets/chime.WAV")==true)
            print("PASS • contextual file suggestions and all mapped tool plan drafts, size and decision guards")
            print("PASS • shared Studio panel inventory, discoverability, duplicates and broken links")
        }
        let commit=String(repeating:"c",count:40)
        let profile=try Profile(api:"https://mags-test.example.workers.dev",origin:"https://test.auth.us-east-1.amazoncognito.com",clientId:"abcde123",commit:commit).checked()
        do {
            let folder=FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer {try? FileManager.default.removeItem(at:folder)}
            let a=Journal(file:folder.appendingPathComponent("a/profile.json"))
            let b=Journal(file:folder.appendingPathComponent("b/profile.json"))
            var feed=try JSONDecoder().decode(DesktopActivity.self,from:Data(#"{"v":1,"feed":"f","items":[],"cursor":2}"#.utf8))
            feed.pages=[page.digest]
            let entry=Entry(path:"Docs/Studio/Events/f/0.json",blob:Entry.Blob(h:page.digest,size:page.count,parts:[page.digest]))
            let space=Workspace(scope:commit,head:Pointer(revision:1,digest:page.digest),manifest:Manifest(v:1,revision:1,parent:"",files:[entry]))
            let online=Transport(profile:profile,token:"fixture"){req in
                (page,HTTPURLResponse(url:req.url!,statusCode:200,httpVersion:nil,headerFields:nil)!)
            }
            let offline=Transport(profile:profile,token:"fixture"){_ in throw Issue.stale}
            let first=try await online.history(feed,space:space,journal:a)
            check(first["a"]?.map{$0.seq}==[2,1])
            do { _=try await offline.history(feed,space:space,journal:b);fatalError("Cross-device history") }catch Issue.stale{}
            _=try await online.history(feed,space:space,journal:b)
            for phone in [a,b]{
                let replay=try await offline.history(feed,space:space,journal:phone)
                check(replay["a"]?.map{$0.state}==["failed","running"])
            }
            print("PASS • independent phone journals preserve verified desktop transitions across offline restart")
        }
        do {
            let limited=try Profile(api:"https://mags-limited.example.workers.dev",origin:profile.origin,clientId:profile.clientId,commit:commit).checked()
            let busy=Transport(profile:limited,token:"fixture",send:{ req in
                (Data("Too many requests".utf8),HTTPURLResponse(url:req.url!,statusCode:429,httpVersion:nil,headerFields:nil)!)
            })
            do { _=try await busy.events(after:0);fatalError("Expected HTTP 429") } catch Issue.server(429) {}
            let quota=Transport(profile:limited,token:"fixture",send:{ req in
                (Data("<title>Error 1027</title>".utf8),HTTPURLResponse(url:req.url!,statusCode:429,httpVersion:nil,headerFields:["Content-Type":"text/html; charset=UTF-8"])!)
            })
            do { _=try await quota.events(after:0);fatalError("Expected account limit") } catch Issue.dailyLimit {}
            let paused=Transport(profile:limited,token:"fixture",send:{ _ in fatalError("Repeated request during account limit") })
            do { _=try await paused.events(after:0);fatalError("Expected a shared pause") } catch Issue.dailyLimit {}
            check(Issue.dailyLimit.localizedDescription.contains("resets"))
            print("PASS • quota detection, shared retry delay and distinct transient throttling")
        }
        do {
            let a=Data([0,0,0,20])+Data("ftyp".utf8)+Data(repeating:0,count:4194296)
            let b=Data("last".utf8)
            let id=Data("id".utf8).digest
            let cut=FilmFeed.Cut(id:id,idea:"idea-1",state:"ready",mode:"preview",hash:(a+b).digest,bytes:a.count+b.count,parts:[a.digest,b.digest],duration:32,voice:"Captions",receipt:nil)
            check(cut.valid("idea-1") && !cut.valid("idea-2"))
            let mock=Transport(profile:profile,token:"test",send:{ request in
                let url=request.url!
                return (url.lastPathComponent==a.digest ? a:b, HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
            })
            let local=try await mock.movie(cut,scope:commit)
            defer {try? FileManager.default.removeItem(at:local)}
            try check(Data(contentsOf:local)==a+b)
            let wrong=FilmFeed.Cut(id:id,idea:"idea-1",state:"ready",mode:"preview",hash:a.digest,bytes:a.count+b.count,parts:[a.digest,b.digest],duration:32,voice:"Captions",receipt:nil)
            do {_=try await mock.movie(wrong,scope:commit);fatalError("Accepted a corrupt film")}catch Issue.invalid{}
            print("PASS • verified two-part movie, workflow identity and corrupt final digest")
        }
        rejects { _=try Profile(api:"https://fake.example.com",origin:profile.origin,clientId:profile.clientId,commit:commit).checked() }
        rejects { _=try Workspace.scope(for:"../../tmp") }
        rejects { _=try Draft.preview(commit:commit,width:129,height:50,seed:0,dress:false) }
        rejects { _=try Draft.block(commit:commit,width:1,depth:-1,height:2) }
        let savedHash=String(repeating:"a",count:64)
        let retained=WorkerRecovery(scope:commit,parent:savedHash,digest:String(repeating:"b",count:64),artifact:savedHash,role:"unity-systems",tool:"level_generate",expected:81,outcome:nil,count:nil,branch:nil)
        let late=Job(id:"late",state:"uncertain",commit:commit,input:String(repeating:"d",count:64),revision:3,index:0,plan:["project.run"],outputs:[],recovery:retained,reason:"workspace-advanced")
        check(late.valid && late.artifacts == [savedHash,late.input] && !late.canApprove && !late.canCancel)
        check(late.recovery?.pending == true && !late.needsAttention && late.guidance?.contains("81") == true)
        var issue=late;issue.recovery=nil;issue.reason="publish"
        check(issue.needsAttention && issue.guidance?.contains("commit history")==true)
        var billingIssue=issue;billingIssue.reason="openai-billing"
        check(billingIssue.needsAttention && billingIssue.guidance?.contains("paid API credits")==true)
        let decodedLate=try JSONDecoder().decode(Job.self,from:JSONEncoder().encode(late))
        check(decodedLate==late)
        do {
            let scope=try Workspace.scope(for:"studio-a")
            let other=try Workspace.scope(for:"studio-b")
            let raw=try JSONSerialization.data(withJSONObject:["scope":scope,"digest":savedHash,"revision":12,
                "tool":"unity_run_tests","role":"unity-systems","args":["mode":"EditMode"]])
            var historic=Job(id:"check-history",state:"running",commit:commit,input:raw.digest,revision:1,index:0,plan:["project.run"],outputs:[])
            check(!historic.belongs(to:scope) && !historic.belongs(to:nil))
            let verified=try JobTarget.verified(raw,for:historic)
            rejects { _=try JobTarget.verified(raw+Data(" ".utf8),for:historic) }
            historic.target=verified
            historic.submittedAt=1700000000000
            check(historic.submitted != nil && historic.valid && historic.belongs(to:scope) && !historic.belongs(to:other))
            check(historic.matchesSearch("systems TESTS") && historic.matchesSearch("unity_run_tests") && !historic.matchesSearch("upload"))
            let snap=try Snapshot().applying([Event(seq:1,type:"submit",job:historic)])
            var done=Job(id:historic.id,state:"done",commit:commit,input:raw.digest,revision:2,index:1,plan:["project.run"],outputs:[savedHash])
            let next=try snap.applying([Event(seq:2,type:"finish",job:done)])
            check(next.jobs[historic.id]?.target==verified && next.jobs[historic.id]?.submittedAt==historic.submittedAt)
            done.target=JobTarget(scope:other,digest:savedHash,revision:12,role:"unity-systems",tool:"unity_run_tests")
            rejects { _=try snap.applying([Event(seq:2,type:"finish",job:done)]) }
            rejects { _=try JobTarget.verified(raw,for:done) }
            print("PASS • workspace-specific job history, search, old record migration, tamper checks and stable identity")
        }
        do {
            let old=Data("old".utf8).digest, editedHash=Data("Mac".utf8).digest, new=Data("new".utf8).digest
            let paths=["Assets/Sprite.png","Assets/Sprite.png.meta","Docs/report.md"]
            let changes=paths.enumerated().map { n,path in
                WorkflowRecord.Execution.Change(path:path,before:old,after:new,bytes:3,partnerBefore:n==2 ? nil:old)
            }
            let files=paths.enumerated().map { n,path in
                Entry(path:path,blob:.init(h:n==1 ? editedHash:old,size:3,parts:[n==1 ? editedHash:old]))
            }
            let workspace=Workspace(scope:commit,head:Pointer(revision:8,digest:new),manifest:Manifest(v:1,revision:8,parent:old,files:files))
            let merge=WorkflowMerge(changes:changes,space:workspace,card:new)!
            check(merge.fingerprint=="0f509abb6b6785748bd817373a5381425e00958110e049c297457b6e4fce34f5")
            check(merge.conflicts.count==1 && merge.conflicts[0].files.count==2 && merge.suffix([:])==nil)
            let pick=[merge.choiceKey(paths[0]):false]
            check(merge.suffix(pick)==" choices-v1 "+merge.fingerprint+" 001")
            check(merge.suffix([merge.choiceKey(paths[0]):true])==" choices-v1 "+merge.fingerprint+" 111")
            check(WorkflowMerge(changes:changes,space:workspace,card:old)?.suffix(pick)==nil)
            let alone=WorkflowMerge(changes:[changes[0]],space:workspace,card:new)!
            check(alone.conflicts[0].locked && alone.suffix([alone.choiceKey(paths[0]):true])==nil)
            print("PASS • conflict grouping and pinned choices match the Mac and worker for an edited Unity sidecar")
        }
        do {
            let scope=try Workspace.scope(for:"orchard")
            let old=Entry.Blob(h:savedHash,size:10,parts:[savedHash])
            let source=Manifest(v:1,revision:7,parent:savedHash,files:[Entry(path:"Art/lantern.glb",blob:old),Entry(path:"Art/old.png",blob:old)])
            let encoded=try JSONEncoder().encode(source)
            let newer=Manifest(v:1,revision:8,parent:encoded.digest,files:[Entry(path:"Art/lantern.glb",blob:.init(h:Data("model".utf8).digest,size:5,parts:[savedHash])),Entry(path:"Art/new.png",blob:old)])
            let head=Pointer(revision:8,digest:try JSONEncoder().encode(newer).digest)
            let space=Workspace(scope:scope,head:head,manifest:newer)
            func previous(_ args:[String:Any],tool:String="extmodels_import",state:String="failed") throws -> (Data,Job) {
                let raw=try JSONSerialization.data(withJSONObject:["scope":scope,"digest":encoded.digest,"revision":7,
                    "tool":tool,"role":tool=="codex" ? "studio":"3d-modeling","args":args])
                let job=Job(id:"previous",state:state,commit:commit,input:raw.digest,revision:3,index:0,plan:["project.run"],outputs:[])
                return (raw,job)
            }
            let (raw,job)=try previous(["rightsConfirmed":true,"path":"Art/lantern.glb","extra":["file":"Art/old.png"],"list":["Art/new.png"]])
            let api=Transport(profile:profile,token:"fixture") { req in
                let url=req.url!
                let bytes=url.lastPathComponent==encoded.digest ? encoded : raw
                return (bytes, HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
            }
            let prior=try await api.previousTask(job,in:space)
            check(prior.differences.compactMap{$0["state"]}==["changed","created","removed"])
            check(prior.args["rightsConfirmed"]==nil && prior.matches(space))
            check(!prior.matches(Workspace(scope:scope,head:Pointer(revision:9,digest:savedHash),manifest:newer)))
            rejects { _=try PreviousTask(job:job,raw:raw,original:source,space:Workspace(scope:commit,head:head,manifest:newer)) }
            for command in ["approve feature"," revise Feature","reject FEATURE","apply workflow","discard workflow","review asset","Retry Workflow","plan backlog"] {
                let (cmd,j)=try previous(["prompt":command+" cloud-123 abc"],tool:"codex")
                rejects { _=try PreviousTask(job:j,raw:cmd,original:source,space:space) }
            }
            let (cmd,j)=try previous(["prompt":"feature: Light the orchard\n\nProject references\n- Art/old.png"],tool:"codex",state:"done")
            let copy=try PreviousTask(job:j,raw:cmd,original:source,space:space)
            check(copy.differences.first?["state"]=="removed")
            let (active,running)=try previous(["prompt":"hello"],tool:"codex",state:"running")
            rejects { _=try PreviousTask(job:running,raw:active,original:source,space:space) }
            check(!late.mayCopy)
            print("PASS • verified editable drafts exclude approvals and attestations, pin scope and compare changed, new and missing files")
        }
        do {
            let id="cloud-"+UUID().uuidString.lowercased()
            func record(_ gate:String,_ state:String?=nil) throws -> WorkflowRecord {
                let x:[String:Any]=["gate":gate,"source":id,"idea":"check","blueprintDigest":savedHash,
                    "blueprint":["title":"Light","summary":"a","tasks":[],"critique":[]] as [String:Any],
                    "execution":["state":state ?? gate,"tasks":[["id":"task","state":"failed"]]] as [String:Any]]
                return try JSONDecoder().decode(WorkflowRecord.self,from:try JSONSerialization.data(withJSONObject:x))
            }
            for gate in ["failed","merge-needs-review"] {
                let flow=try record(gate)
                check(flow.needsReview && flow.canClose && flow.canRetry==(gate=="failed"))
                try check(flow.closeCommand(original:id,digest:savedHash,followup:true)=="discard workflow "+id+" "+savedHash+" followup-v1")
                try check(flow.closeCommand(original:id,digest:savedHash,followup:false).hasSuffix(" close-v1"))
                rejects{_=try flow.closeCommand(original:"cloud-"+UUID().uuidString.lowercased(),digest:savedHash,followup:true)}
            }
            for gate in ["applied","discarded","ready-for-review","awaiting-asset-review","approved-queued"] {
                try check(!record(gate).canClose)
            }
            try check(!record("failed","approved-queued").canClose)
            print("PASS • closing or returning a blocked workflow requires the exact execution and report")
        }
        var enabled=profile
        enabled.extraLayouts=true
        let mesh=try Draft.block(commit:commit,width:1,depth:2,height:3)
        check(!profile.permits(mesh) && !enabled.permits(mesh))
        enabled.mesh=true
        check(enabled.permits(mesh))
        check(profile.hostedKinds==[.bsp] && enabled.hostedKinds==PreviewKind.allCases)
        let closed=Transport(profile:profile,token:"fixture") { _ in fatalError("Disabled request touched the network") }
        do { try await closed.deliver(mesh);fatalError() } catch Issue.disabledPreview {}
        for kind in PreviewKind.allCases {
            for dress in [false,true] {
                let sample=try Draft.preview(commit:commit,width:kind.limit,height:24,seed:2147483647,dress:dress,kind:kind)
                check(enabled.permits(sample))
                check(profile.permits(sample)==(kind == .bsp))
                if kind != .bsp {
                    do { try await closed.deliver(sample);fatalError() } catch Issue.disabledPreview {}
                }
                let bytes=sample.payload!
                let input=try JSONSerialization.jsonObject(with:bytes) as! [String:Any]
                check(input.keys.sorted()==["height","kind","seed","width"])
                check(input["kind"] as? String==kind.rawValue && input["width"] as? Int==kind.limit)
                check(input["height"] as? Int==24 && input["seed"] as? Int==2147483647)
                check(sample.command.input==bytes.digest && sample.command.commit==commit)
                let stored=try JSONEncoder().encode(Snapshot().enqueue(sample))
                let reopened=try JSONDecoder().decode(Snapshot.self,from:stored)
                check(reopened.outbox.count==1)
                let restored=reopened.outbox[0]
                check(restored.payload==bytes && restored.id==sample.id)
                check(restored.command.job==sample.command.job && restored.command.plan==sample.command.plan)
                rejects { _=try reopened.enqueue(restored) }
                for seed in [-1,2147483648] {
                    rejects { _=try Draft.preview(commit:commit,width:24,height:24,seed:seed,dress:dress,kind:kind) }
                }
                check(sample.command.plan==(dress ? ["level.preview","dressing.preview","review"] : ["level.preview","review"]))
                rejects { _=try Draft.preview(commit:commit,width:kind.limit+1,height:24,seed:0,dress:dress,kind:kind) }
                rejects { _=try Draft.preview(commit:commit,width:24,height:kind.limit+1,seed:0,dress:dress,kind:kind) }
            }
        }
        print("PASS • four preview generators, eight plans, seed and dimension limits, queued request identity and input digests")
        let item=try Draft.preview(commit:commit,width:48,height:32,seed:42,dress:true)
        let cmd=item.command
        let j=Job(id:cmd.job,state:"queued",commit:commit,input:cmd.input!,revision:1,index:0,plan:cmd.plan!,outputs:[])
        let event=Event(seq:1,type:"submit",job:j)
        let failedItem=SharedBacklog.Item(id:UUID().uuidString.lowercased(),prompt:"Review art",priority:4,status:"failed")
        let build=SharedBacklog.Item(id:UUID().uuidString.lowercased(),prompt:"studio-job: build {\"target\":\"linux64\",\"development\":true}\nTest project",priority:1,status:"queued",labels:["studio-job"])
        check(build.needsDesktop && !failedItem.needsDesktop)
        check(build.jobSummary=="Build\nDevelopment · On\nTarget · linux64\nTest project")
        var backlog=SharedBacklog(items:[failedItem])
        try backlog.retry(failedItem)
        check(backlog.items.count==1 && backlog.items[0].id != failedItem.id && backlog.items[0].retryOf==failedItem.id && backlog.items[0].priority==4)
        rejects { try backlog.retry(failedItem) }
        try backlog.remove(backlog.items[0])
        var active=failedItem; active.status="approved-queued"
        backlog.items=[active]; rejects { try backlog.remove(active) }
        let dir=FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at:dir,withIntermediateDirectories:true)
        defer { try? FileManager.default.removeItem(at:dir) }
        let journal=Journal(file:dir.appendingPathComponent("journal"))
        let queue=try Snapshot().enqueue(item)
        try journal.save(queue)
        rejects { _=try queue.enqueue(item) }
        let receipt=try JSONEncoder().encode(event)
        var seen=[String]()
        var api=Transport(profile:profile,token:"fixture") { req in
            let url=req.url!
            check(req.value(forHTTPHeaderField:"Authorization")=="Bearer fixture")
            var data=Data()
            switch req.httpMethod {
            case "PUT":
                check(req.httpBody?.digest==cmd.input)
                data=try JSONEncoder().encode(["digest":cmd.input!])
            case "POST":
                let c=try JSONDecoder().decode(Command.self,from:req.httpBody!)
                seen.append(c.id)
                if seen.count==1 {throw Issue.lost}
                data=receipt
            default:data=try JSONEncoder().encode([event])
            }
            return (data,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        do {try await api.deliver(item);fatalError()}catch Issue.lost {}
        var restored=try journal.load()
        try await api.deliver(restored.outbox[0])
        check(seen==[cmd.id,cmd.id])
        check(restored.cursor==0)
        restored.outbox.removeFirst()
        let next=try restored.applying(await api.events(after:0))
        try journal.save(next)
        try check(journal.load().cursor==1)
        rejects { _=try next.applying([event]) }
        rejects { _=try next.applying([Event(seq:2,type:"finish",job:j)]) }
        let ready=Job(id:j.id,state:"review",commit:commit,input:j.input,revision:5,index:2,plan:j.plan,outputs:[j.input,j.input])
        rejects { _=try Draft.decision(ready,approve:true,displayed:"other") }
        _=try Draft.decision(ready,approve:true,displayed:j.input)
        let note=Data("First pass".utf8)
        let blob:[String:Any]=["h":note.digest,"parts":[note.digest],"size":note.count]
        let manifest=try JSONSerialization.data(withJSONObject:["revision":1,"v":1,"parent":"","files":[["Docs/test.md",blob],["Docs/deleted.md",NSNull()]]])
        let pointer=Pointer(revision:1,digest:manifest.digest)
        var fail=false
        api.send={ req in
            let url=req.url!
            var data=Data(),status=200
            if url.path.contains("/files/") {
                if req.httpMethod=="PUT" {status=409} else {data=try JSONEncoder().encode(pointer)}
            } else if req.httpMethod=="PUT" {data=try JSONEncoder().encode(["digest":req.httpBody!.digest])}
            else {data = url.lastPathComponent==note.digest ? (fail ? Data() : note) : manifest}
            return (data,HTTPURLResponse(url:url,statusCode:status,httpVersion:nil,headerFields:nil)!)
        }
        let space=try await api.workspace(named:"playtest")
        check(space.visible.count==1)
        let entry=space.visible[0]
        let bytes=try await api.contents(entry,in:space)
        check(bytes==note)
        do { _=try await api.saveNote("Device edit",entry:entry,in:space);fatalError() } catch Issue.conflict {}
        fail=true
        do { _=try await api.contents(entry,in:space);fatalError() } catch Issue.invalid {}
        do {
            let feed=UUID().uuidString.lowercased()
            let sample=Date(timeIntervalSince1970:2000000)
            let totals=#"{"input":53,"cachedInput":12,"output":18,"reasoning":5,"total":71}"#
            let raw="{\"v\":1,\"usage\":{\"total\":2,\"rows\":[{\"at\":1999999000,\"tokens\":"+totals+",\"role\":\"qa-telemetry\"},{\"at\":1850000000,\"tokens\":"+totals+",\"role\":\"qa-telemetry\"}]}}"
            let wrapped=Data(("{\"v\":1,\"captured\":1999999000,\"feed\":\""+feed+"\",\"digest\":\""+Data(raw.utf8).digest+"\",\"reports\":"+raw+"}\n").utf8)
            let report=try DesktopReport.decode(wrapped,feed:feed,now:sample)
            check(report.reports.usage?.totals(days:1,at:sample).first?.1==71)
            check(report.reports.usage?.totals(days:7,at:sample).first?.1==142)
            do {_=try DesktopReport.decode(wrapped,feed:UUID().uuidString.lowercased(),now:sample);fatalError()}catch Issue.invalid{}
            let corrupt=Data(String(decoding:wrapped,as:UTF8.self).replacingOccurrences(of:"qa-telemetry",with:"orchestrator").utf8)
            do {_=try DesktopReport.decode(corrupt,feed:feed,now:sample);fatalError()}catch Issue.invalid{}
            print("PASS • report integrity, source identity, daily and weekly token windows")
        }
        try checkpointReviewContract()
        let screen=UUID().uuidString.lowercased(),session=UUID().uuidString.lowercased()
        let card: [String:Any]=["title":"Test","summary":"Plan","tasks":[["id":"qa","title":"Test","role":"qa-telemetry","detail":"Run","deps":[]] as [String:Any]]]
        let review=String(decoding:try JSONSerialization.data(withJSONObject:["idea":"idea-x","card":card]),as:UTF8.self)
        let raw:[String:Any]=["id":"idea-x","title":"Test","updated":123,"gate":"awaiting-approval","tasks":[],"review":review]
        let idea=try JSONDecoder().decode(DesktopActivity.Run.self,from:JSONSerialization.data(withJSONObject:raw))
        check(idea.plan?.card.tasks.first?.id=="qa")
        do {
            let token=Data("attempt".utf8).digest
            let offer=Pickup(attempt:token,id:nil,commitref:nil,input:nil)
            let prior=DesktopActivity.Step(id:"saved",title:"Saved",role:"unity-systems",status:"done",deps:[],summary:nil,attempts:1,retries:0)
            let active=DesktopActivity.Step(id:"qa",title:"Check",role:"qa-telemetry",status:"running",deps:["saved"],summary:nil,attempts:1,retries:0,attempt:token,brief:"Test only changes")
            func workflow(_ steps:[DesktopActivity.Step])->DesktopActivity.Run {
                DesktopActivity.Run(id:"qa-flow",title:"QA",gate:"approved",updated:1,revision:nil,review:nil,tasks:steps)
            }
            let text=try offer.prompt(workflow([prior,active]),active)
            check(text.contains("Test only changes") && text.contains("Completed tasks • saved"))
            rejects{_=try offer.prompt(workflow([active]),active)}
            rejects{_=try offer.prompt(workflow([prior,active]),prior)}
            let stale=Pickup(attempt:Data("other".utf8).digest,id:nil,commitref:nil,input:nil)
            rejects{_=try stale.prompt(workflow([prior,active]),active)}
            check(!Pickup(attempt:token,id:screen,commitref:nil,input:nil).valid)
            let accepted=Pickup(attempt:token,id:session,commitref:commit,input:token)
            check(accepted.valid && accepted.job=="cloud-"+session)
            let returned:[String:Any]=["returned":true,"attempt":token,"id":session]
            try accepted.verifyReturn(JSONSerialization.data(withJSONObject:returned))
            try accepted.verifyReturn(JSONSerialization.data(withJSONObject:returned.merging(["duplicate":true]){$1}))
            for bad:[String:Any] in [["returned":false],["attempt":stale.attempt],["id":screen],["returned":1]] {
                rejects{try accepted.verifyReturn(JSONSerialization.data(withJSONObject:returned.merging(bad){$1}))}
            }
            rejects{try accepted.verifyReturn(JSONSerialization.data(withJSONObject:["returned":true]))}
            rejects{try offer.verifyReturn(JSONSerialization.data(withJSONObject:returned))}
            print("PASS • interrupted pickup requires the exact attempt, verified dependencies and a complete claim receipt")
        }
        do {
            var finished=raw
            finished["gate"]="approved"
            finished["tasks"]=[["id":"qa","title":"Test","role":"qa-telemetry","status":"done","attempts":1,"retries":0] as [String:Any]]
            func latest() throws -> DesktopActivity.Run {
                try JSONDecoder().decode(DesktopActivity.Run.self,from:JSONSerialization.data(withJSONObject:finished))
            }
            try check(latest().stateLabel=="Tasks complete")
            finished["mergeState"]="merge blocked"
            try check(latest().mergeBlocked)
            try check(!latest().canRetry)
            finished["mergeState"]="merged"
            finished["mergeCommit"]=commit
            finished["originalTitle"]="Test"
            finished["title"]="Test · Merged"
            let merged=try latest()
            check(merged.stateLabel=="Merged" && merged.mergeCommit==commit && merged.displayTitle=="Test")
            finished["tasks"]=[["id":"qa","title":"Test","role":"qa-telemetry","status":"running","attempts":1,"retries":0] as [String:Any]]
            try check(latest().stateLabel=="Running")
            let first=try latest()
            let primary=DesktopActivity(v:1,feed:screen,items:[first])
            let second=DesktopActivity(v:1,feed:session,items:[first])
            func live(_ feed:String,_ state:String,_ stamp:Int64=125)->LiveRun {
                let source="mac-"+feed
                return LiveRun(id:source+"/"+first.id,title:first.title,state:state,source:source,stamp:stamp,nodes:nil)
            }
            let active=live(screen,"running")
            let cloud=LiveRun(id:"cloud/x",title:"Cloud",state:"running",source:"cloud",stamp:125,nodes:nil)
            let rows=DesktopProgress.rows([primary,second],live:[active,active,cloud])
            check(rows.count==2 && rows.allSatisfy(\.running))
            check(DesktopProgress.activeCount(rows,online:[screen,session])==2)
            check(DesktopProgress.activeCount(rows,online:[screen])==1)
            check(DesktopProgress.activeCount(rows,online:[])==0)
            let mixed=DesktopProgress.rows([primary,second],live:[live(screen,"merged"),live(session,"running")])
            check(DesktopProgress.activeCount(mixed,online:[screen,session])==1)
            check(mixed.first?.feed==session && mixed.last?.row.state=="merged")
            check(mixed.last?.row.nodes?.first?.id=="qa")
            check(mixed.first?.row.stamp==125 && mixed.first?.row.nodes?.count==1)
            let detail=LiveRun(id:active.id,title:active.title,state:"running",source:active.source,stamp:126,
                               nodes:[LiveNode(id:"next",title:"Next",role:"qa",status:"running",deps:[],summary:nil)])
            let newest=DesktopProgress.rows([primary,second],live:[detail,active])
            check(newest.first?.row.nodes?.first?.id=="next" && newest.last?.row.nodes?.first?.id=="qa")
            check(DesktopProgress.rows([],live:[active,cloud]).count==1)
            check(DesktopProgress.rows([primary],live:[live(screen,"merged")]).filter(\.running).isEmpty)
            check(DesktopProgress.rows([primary],live:[live(screen,"done",99)]).first?.running==true)
            check(DesktopProgress.rows([DesktopActivity(v:1,feed:screen,items:[merged])],live:[active]).first?.running==false)
            check(DesktopProgress.rows([],live:[live("invalid","running")]).isEmpty)
            let cleared=DesktopActivity(v:1,feed:screen,items:[],removed:[first.id])
            let retained=DesktopProgress.rows([cleared,second],live:[active])
            check(retained.count==1 && retained.first?.feed==session)
            var held=first
            held.manualPause=true
            check(DesktopProgress.rows([DesktopActivity(v:1,feed:screen,items:[held])],live:[]).first?.running==false)
            for op in ["pause-workflow","resume-workflow","pause-task","resume-task","cancel-workflow","delete-workflow"] {
                let r=DesktopDevice.Receipt(id:session,op:op,state:"started")
                check(r.valid && r.action != "Start planning" && !r.message.contains("planning"))
            }
            print("PASS • manual holds, workflow controls and per-desktop removals with stale live data")
            print("PASS • desktop progress reconciles live and checkpoint rows per Mac, excludes cloud jobs and preserves merges")
            print("PASS • legacy completion, blocked merge, merged commit and active work")
        }
        var changed=raw;changed["id"]="other"
        let mismatch=try JSONDecoder().decode(DesktopActivity.Run.self,from:JSONSerialization.data(withJSONObject:changed))
        check(mismatch.plan==nil)
        let toolID=UUID().uuidString.lowercased(),toolText="gamedev-studio / unity_compile\n\n{}"
        let imageHash=Data("icon".utf8).digest
        let imagePath="_Staging/idea-art/sprites/Apple.png"
        let offerRaw:[String:Any]=["id":"12","idea":"idea-art","role":"2d-ui-design","kind":"sprite","head":String(repeating:"c",count:40),"notes":"Apple","revision":2,
            "files":[["path":imagePath,"destination":"Assets/_Project/Art/Sprites/idea-art/Apple.png","hash":imageHash,"size":4] as [String:Any]]]
        let offerBytes=try JSONSerialization.data(withJSONObject:offerRaw)
        let change:[String:Any]=["status":"added","path":"Assets/UI/Badge.png","after":"8df35e50e47053078b426ac47707d0c117e4ebb1","bytes":4,"binary":true,"insertions":0,"deletions":0]
        let changes:[String:Any]=["id":"idea-art","title":"Badge","source":"studio/idea-art/integration","branch":"main",
            "base":String(repeating:"b",count:40),"head":String(repeating:"c",count:40),"checked":321,"tasks":2,"qa":["Passed"],"files":[change]]
        let diff=try JSONSerialization.data(withJSONObject:changes)
        let mobileMerge=["id":"idea-art","digest":diff.digest]
        let mobileAsset=["id":"12","body":String(decoding:offerBytes,as:UTF8.self),"digest":offerBytes.digest]
        let pending=["id":toolID,"body":toolText,"digest":Data(toolText.utf8).digest]
        api.send={req in
            let url=req.url!
            check(url.path.contains("/desktop-requests/"+space.scope+"/") && req.httpMethod=="POST")
            let query=try JSONDecoder().decode([String:String].self,from:req.httpBody!)
            let value:[String:Any]
            if query["op"]=="devices" {
                check(query["mergeReviews"]=="v1" && query["assetReviews"]=="v1")
                value=["devices":[["feed":screen,"label":"Mac","session":session,"online":true,"age":3,"reviewVersion":2,"tool":pending,"merges":["items":[mobileMerge],"local":0] as [String:Any],"assets":["items":[mobileAsset],"local":0] as [String:Any]] as [String:Any]]]
            } else {
                check(query["session"]==session && url.lastPathComponent==screen)
                if query["op"]=="merge" {
                    check(query["digest"]==diff.digest && query["idea"]=="idea-art" && query.count==5)
                } else if query["op"]=="approve" {
                    check(query["digest"]==Data(review.utf8).digest && query["idea"]=="idea-x" && query["prompt"]==nil)
                } else if ["revise","reject"].contains(query["op"]) {
                    check(query["digest"]==Data(review.utf8).digest && query["idea"]=="idea-x" && query["prompt"]=="Adjust QA")
                } else if ["allow-tool","decline-tool"].contains(query["op"]) {
                    check(query["idea"]==toolID && query["digest"]==pending["digest"] && query["body"]==nil && query["prompt"]==nil)
                } else if ["asset-accept","asset-send-back","asset-reject"].contains(query["op"]) {
                    check(query["digest"]==offerBytes.digest && query["idea"]=="12" && query["body"]==nil)
                    check(query["prompt"]==(query["op"]=="asset-accept" ? nil : "Simplify"))
                } else { check(query["op"]=="start" && query["prompt"]=="Brief" && query["digest"]==nil) }
                value=["op":query["op"]!,"id":query["id"]!,"state":"queued"]
            }
            return (try JSONSerialization.data(withJSONObject:value),HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        let devices=try await api.desktops(in:space)
        check(devices.count==1 && devices[0].ready)
        let merge=devices[0].merges!.items[0]
        do {
            let rows:[[String:Any]]=[["gate":"revisions","state":"passed","count":0],
                ["gate":"codeHealth","state":"warning","count":2],
                ["gate":"visuals","state":"unavailable","count":0]]
            func verified(_ list:[[String:Any]])throws ->MacMerge.Detail {
                var detail=changes
                detail["checks"]=list
                let raw=try JSONSerialization.data(withJSONObject:detail)
                return try MacMerge(id:merge.id,digest:raw.digest).verified(raw)
            }
            try check(verified(rows).checks?.count==3)
            rejects{_=try verified(rows+rows)}
            rejects{_=try verified([rows[1]])}
            rejects{_=try verified(rows+[["gate":"coverage","state":"blocked","count":1]])}
            rejects{_=try verified(rows+[["gate":"queue","state":"passed","count":1]])}
            func checkpoint(_ id:String,_ state:String)throws ->DesktopActivity.Run{
                let item:[String:Any]=["id":id,"gate":"approved","updated":123,"title":"Badge","mergeState":state,
                    "tasks":[["id":"test","title":"Test","status":"done","role":"qa-telemetry","attempts":1,"retries":0] as [String:Any]]]
                return try JSONDecoder().decode(DesktopActivity.Run.self,from:JSONSerialization.data(withJSONObject:item))
            }
            let ready=try checkpoint(merge.id,"ready to merge")
            let blocked=try checkpoint(merge.id,"merge blocked")
            check(ready.mergeOffer(on:devices[0],feed:screen)==merge)
            check(ready.mergeOffer(on:devices[0],feed:session)==nil)
            check(ready.mergeOffer(on:nil,feed:screen)==nil)
            check(blocked.showsMergeChecks && blocked.mergeOffer(on:devices[0],feed:screen)==nil)
            try check(checkpoint("other","ready to merge").mergeOffer(on:devices[0],feed:screen)==nil)
            try check(!checkpoint(merge.id,"merged").showsMergeChecks)
            let runIndex=ReviewIndex(scope:space.scope,entries:[],cloud:[],desktop:[DesktopActivity(v:1,feed:screen,items:[blocked])])
            check(ReviewSummary(jobs:[],devices:[],index:runIndex).waiting==1)
            let snapshot:[String:Any]=["id":merge.id,"state":"blocked","checked":123,
                "rows":[["gate":"conflicts","state":"blocked","count":2] as [String:Any]]]
            func decode(_ records:[[String:Any]])throws -> DesktopReport {
                let project:[String:Any]=["initialized":true,"bundleCommitted":false,"bridgeOnline":false,"mergeChecks":records]
                let raw=try JSONSerialization.data(withJSONObject:["v":1,"project":project] as [String:Any])
                let prefix="{\"v\":1,\"captured\":900,\"feed\":\""+screen+"\",\"digest\":\""+raw.digest+"\",\"reports\":"
                return try DesktopReport.decode(Data(prefix.utf8)+raw+Data("}\n".utf8),feed:screen)
            }
            try check(decode([snapshot]).reports.project?.mergeChecks?.first?.rows.first?.count==2)
            let privateReview:[String:Any]=["feed":screen,"label":"Desktop","session":session,"online":true,"age":3,"reviewVersion":2,
                "merges":["items":[],"local":1] as [String:Any]]
            let restricted=try JSONDecoder().decode(DesktopDevice.self,from:JSONSerialization.data(withJSONObject:privateReview))
            let localIndex=ReviewIndex(scope:space.scope,entries:[],cloud:[],desktop:[
                DesktopActivity(v:1,feed:screen,items:[ready,try checkpoint("old","merged")]),
                DesktopActivity(v:1,feed:session,items:[try checkpoint("other","ready to merge")])])
            check(restricted.unofferedMerges(in:localIndex).map{$0.id}==[merge.id])
            check(restricted.unofferedMerges(in:nil).isEmpty && devices[0].unofferedMerges(in:localIndex).isEmpty)
            check(ReviewSummary(jobs:[],devices:[restricted],index:localIndex).mac==1)
            check(ready.mergeOffer(on:restricted,feed:screen)==nil)
            var restrictedRow=snapshot
            restrictedRow["restriction"]="overlap"
            try check(decode([restrictedRow]).reports.project?.mergeChecks?.first?.reviewIssue?.contains("overlap")==true)
            restrictedRow["restriction"]="arbitrary untrusted diagnostic"
            try check(decode([restrictedRow]).reports.project?.mergeChecks?.first?.reviewIssue?.contains("arbitrary")==false)
            print("PASS restricted review stays open on the correct feed without approval authority")
            rejects{_=try decode([snapshot,snapshot])}
            var invalid=snapshot;invalid["state"]="ready"
            rejects{_=try decode([invalid])}
            invalid=snapshot;invalid["head"]="fake"
            rejects{_=try decode([invalid])}
            invalid["head"]=String(repeating:"0",count:40)
            invalid["base"]=String(repeating:"a",count:40)
            rejects{_=try decode([invalid])}
            let suite="mags-review-tests-"+UUID().uuidString
            let prefs=UserDefaults(suiteName:suite)!
            defer{prefs.removePersistentDomain(forName:suite)}
            let decision=DecisionIdentity(scope:space.scope,feed:screen,idea:merge.id,kind:"merge",digest:merge.digest,defaults:prefs)
            check(!decision.reserve(UUID(),action:.approve,on:devices[0]))
            let ticket=UUID()
            check(decision.reserve(ticket,action:.merge,on:devices[0]))
            let reopened=DecisionIdentity(scope:space.scope,feed:screen,idea:merge.id,kind:"merge",digest:merge.digest,defaults:UserDefaults(suiteName:suite)!)
            check(reopened.pending(on:nil) && !reopened.reserve(UUID(),action:.merge,on:devices[0]))
            reopened.releaseRejected(UUID(),action:.merge)
            reopened.releaseRejected(ticket,action:.approve)
            check(reopened.pending(on:nil))
            reopened.releaseRejected(ticket,action:.merge)
            check(!reopened.pending(on:nil) && reopened.reserve(ticket,action:.merge,on:devices[0]))
            let changed=DecisionIdentity(scope:space.scope,feed:screen,idea:merge.id,kind:"merge",digest:Data("changed".utf8).digest,defaults:prefs)
            check(!changed.pending(on:devices[0]))
            let plan=DecisionIdentity(scope:space.scope,feed:screen,idea:merge.id,kind:"plan",digest:merge.digest,defaults:prefs)
            check(plan.reserve(UUID(),action:.revise,on:devices[0]))
            check(!plan.reserve(UUID(),action:.approve,on:devices[0]))
            func receipt(_ state:String,_ op:String="merge")->DesktopDevice {
                DesktopDevice(reviewVersion:2,tool:nil,feed:screen,label:"Lab",session:session,online:true,age:1,
                              last:.init(id:ticket.uuidString.lowercased(),op:op,state:state))
            }
            for state in ["expired","failed","started","queued"] {check(reopened.pending(on:receipt(state)))}
            check(reopened.pending(on:receipt("stale","approve")))
            check(!reopened.pending(on:receipt("stale")))
            check(reopened.reserve(UUID(),action:.merge,on:receipt("stale")))
            check(devices[0].reviewOffers(in:runIndex).isEmpty)
            check(ready.waitsForMerge(on:nil,feed:screen))
            check(!ready.waitsForMerge(on:devices[0],feed:screen))
            let count=ReviewSummary(jobs:[],devices:devices,index:runIndex)
            check(count.phone==2 && count.waiting==1 && runIndex.pending==1)
            print("PASS • blocked offer suppression, disconnected checks, plan isolation and uncertain expiry")
            print("PASS • verified check details, blocked inbox, stale feeds, decision replay and revision isolation")
        }
        let proposal=try merge.verified(diff)
        let zero=String(repeating:"0",count:40)
        for field in ["head","base"] {
            var invalid=changes
            invalid[field]=zero
            let body=try JSONSerialization.data(withJSONObject:invalid)
            rejects { _=try MacMerge(id:merge.id,digest:body.digest).verified(body) }
        }
        var duplicate=devices[0]
        duplicate.merges = .init(items:[merge,merge],local:0)
        do { _=try await api.runOnDesktop(duplicate,in:space,id:UUID(),decision:.merge,merge:merge,reviewed:diff);fatalError() }
        catch Issue.stale {}
        print("PASS • merge approval rejects missing Git IDs and duplicate live offers before submission")
        check(proposal.files[0].matches(Data("icon".utf8)) && !proposal.files[0].matches(Data("Icon".utf8)))
        check(devices[0].pendingReviews==3)
        do {
            let suite="preflight-"+UUID().uuidString
            let prefs=UserDefaults(suiteName:suite)!
            defer{prefs.removePersistentDomain(forName:suite)}
            let decision=DecisionIdentity(scope:space.scope,feed:screen,idea:merge.id,kind:"merge",digest:merge.digest,defaults:prefs)
            let plan=DecisionIdentity(scope:space.scope,feed:screen,idea:idea.id,kind:"plan",digest:Data(review.utf8).digest,defaults:prefs)
            let limited=try Profile(api:"https://mags-approval-limit.example.workers.dev",origin:profile.origin,clientId:profile.clientId,commit:commit).checked()
            let quota=Transport(profile:limited,token:"fixture") {req in
                check(req.httpMethod=="GET")
                return (Data("<title>Error 1027</title>".utf8),HTTPURLResponse(url:req.url!,statusCode:429,httpVersion:nil,
                    headerFields:["Content-Type":"text/html; charset=UTF-8"])!)
            }
            do{_=try await quota.events(after:0);fatalError()} catch Issue.dailyLimit {}
            let ticket=UUID(),peer=devices[0]
            do{_=try await quota.runOnDesktop(peer,in:space,id:ticket,decision:.merge,merge:merge,reviewed:diff) {
                decision.reserve(ticket,action:.merge,on:peer)
            };fatalError()} catch Issue.dailyLimit {}
            do{_=try await quota.runOnDesktop(peer,in:space,id:ticket,approve:idea) {
                plan.reserve(ticket,action:.approve,on:peer)
            };fatalError()} catch Issue.dailyLimit {}
            check(!decision.pending(on:nil) && !plan.pending(on:nil))
            let forbidden=Transport(profile:profile,token:"fixture"){_ in fatalError("Unexpected desktop submission")}
            do{_=try await forbidden.runOnDesktop(peer,in:space,id:ticket,approve:idea,decision:.revise,feedback:" ") {
                fatalError("Invalid draft reached authorization")
            };fatalError()} catch Issue.invalid {}
            do{_=try await forbidden.runOnDesktop(peer,in:space,id:ticket,decision:.merge,merge:merge,reviewed:diff){false};fatalError()} catch Issue.stale {}
            let cancel=Task { @MainActor in
                withUnsafeCurrentTask{$0?.cancel()}
                _=try await forbidden.runOnDesktop(peer,in:space,id:ticket,approve:idea) {fatalError("Cancelled input reserved")}
            }
            do{try await cancel.value;fatalError()} catch is CancellationError {}
            check(!decision.pending(on:nil) && !plan.pending(on:nil))
            var posts=0
            let lost=Transport(profile:profile,token:"fixture"){ req in
                check(req.httpMethod=="POST")
                posts+=1
                throw URLError(.networkConnectionLost)
            }
            do{_=try await lost.runOnDesktop(peer,in:space,id:ticket,decision:.merge,merge:merge,reviewed:diff){
                decision.reserve(ticket,action:.merge,on:peer)
            };fatalError()} catch let error as URLError {check(error.code == .networkConnectionLost)}
            check(posts==1 && decision.pending(on:nil))
            do{_=try await lost.runOnDesktop(peer,in:space,id:UUID(),decision:.merge,merge:merge,reviewed:diff){
                decision.reserve(UUID(),action:.merge,on:peer)
            };fatalError()} catch Issue.stale {}
            check(posts==1)
            print("PASS • no approval hold before dispatch, one persistent merge hold after an uncertain send")
        }
        let confirmation=try await api.runOnDesktop(devices[0],in:space,id:UUID(),decision:.merge,merge:merge,reviewed:diff)
        check(confirmation.op=="merge" && confirmation.state=="queued")
        do { _=try await api.runOnDesktop(devices[0],in:space,id:UUID(),decision:.merge,merge:merge,reviewed:diff+Data([0]));fatalError() } catch Issue.stale {}
        do { _=try await api.runOnDesktop(devices[0],in:space,id:UUID(),decision:.merge,merge:merge);fatalError() } catch Issue.stale {}
        var bad=changes;bad["source"]="studio/another/integration"
        let other=try JSONSerialization.data(withJSONObject:bad)
        do { _=try MacMerge(id:merge.id,digest:other.digest).verified(other);fatalError() } catch Issue.invalid {}
        print("PASS • reviewed Mac merges, Git blob checks, wrong branch, modified and absent review")
        let asset=devices[0].assets!.items[0]
        let art=asset.detail!
        let tree=try art.treeName(project:"cloud-orchard")
        check(tree=="tree-e62b6995ca410ecc8faab6ca1ca0c944c3c94d5749a26d5bf9c9ac65cbe84b74")
        let picture=Entry(path:imagePath,blob:.init(h:imageHash,size:4,parts:[imageHash]))
        let roleTree=Workspace(scope:try Workspace.scope(for:tree),head:space.head,manifest:.init(v:1,revision:1,parent:"",files:[picture]))
        let matched=try art.matchingFiles(in:roleTree)
        check(matched.count==1 && matched[0].path==imagePath)
        do {_ = try art.matchingFiles(in:space);fatalError()} catch Issue.stale {}
        for action in [DesktopDecision.importAsset,.reviseAsset,.rejectAsset] {
            let reply=try await api.runOnDesktop(devices[0],in:space,id:UUID(),decision:action,feedback:action == .importAsset ? "" : "Simplify",asset:asset)
            check(reply.op==action.rawValue)
        }
        let altered=MacAsset(id:"12",body:asset.body+" ",digest:asset.digest)
        check(altered.detail==nil)
        do { _=try await api.runOnDesktop(devices[0],in:space,id:UUID(),decision:.importAsset,asset:altered);fatalError() } catch Issue.stale {}
        do { _=try await api.runOnDesktop(devices[0],in:space,id:UUID(),decision:.rejectAsset,asset:asset);fatalError() } catch Issue.invalid {}
        print("PASS • exact Mac asset files, Git worktree scope, import, revision, rejection and digest drift")
        let planned=try await api.runOnDesktop(devices[0],in:space,id:UUID(),prompt:" Brief ")
        let accepted=try await api.runOnDesktop(devices[0],in:space,id:UUID(),approve:idea)
        check(planned.state=="queued" && accepted.op=="approve")
        for choice in [DesktopDecision.revise,.reject] {
            let receipt=try await api.runOnDesktop(devices[0],in:space,id:UUID(),approve:idea,decision:choice,feedback:" Adjust QA ")
            check(receipt.op==choice.rawValue)
        }
        let prompt=devices[0].tool!
        for choice in [DesktopDecision.allowTool,.declineTool] {
            let receipt=try await api.runOnDesktop(devices[0],in:space,id:UUID(),decision:choice,tool:prompt)
            check(receipt.op==choice.rawValue)
        }
        let stale=DesktopDevice.ToolPrompt(local:nil,id:toolID,body:"Different",digest:prompt.digest)
        check(!stale.valid)
        do { _=try await api.runOnDesktop(devices[0],in:space,id:UUID(),decision:.allowTool,tool:stale);fatalError() } catch Issue.stale {}
        do { _=try await api.runOnDesktop(devices[0],in:space,id:UUID(),approve:idea,decision:.revise,feedback:" ");fatalError() } catch Issue.invalid {}
        let otherID=UUID().uuidString.lowercased()
        let queued=DesktopDevice.Receipt(id:otherID,op:"approve",state:"queued")
        var multiple=devices[0]
        let first=DesktopDevice.Receipt(id:toolID,op:"allow-tool",state:"started",created:1797300001000)
        let earlier=DesktopDevice.Receipt(id:otherID,op:"approve",state:"started",created:1797300000000)
        multiple.recent=[first,earlier]
        check(multiple.confirmed(queued).state=="started" && !multiple.validHistory)
        let recent=DesktopDevice(reviewVersion:2,tool:nil,feed:screen,label:"Mac",session:session,online:true,age:1,last:first,recent:[first,earlier])
        check(recent.validHistory && recent.confirmed(queued).id==otherID)
        let different=DesktopDevice.Receipt(id:otherID,op:"reject",state:"queued")
        check(recent.confirmed(different).state=="queued")
        multiple.recent=[first,first]
        check(!multiple.validHistory)
        print("PASS • recent request history retains earlier decisions and matches exact operation and ticket")
        print("PASS • revision requests, rejection, one-time tool decisions, stale arguments and receipt identity")
        do { _=try await api.runOnDesktop(devices[0],in:space,id:UUID(),approve:mismatch);fatalError() } catch Issue.invalid {}
        print("PASS • paired desktop presence, feature starts and revision-bound approvals")
        print("PASS • profile, input limits, durable replay, feed ordering, approvals, files, conflicts and digest checks")
    }
}

extension Contract {
    static func actionConflicts() async throws {
        func id()->String {UUID().uuidString.lowercased()}
        func encode(_ object:Any)throws->Data {try JSONSerialization.data(withJSONObject:object)}
        let project=try Profile.accountProject(id()),feed=id(),session=id(),target=id(),ticket=UUID()
        let rejected=ticket.uuidString.lowercased(),other=id(),scope=String(repeating:"a",count:40)
        let digest=String(repeating:"b",count:64)
        let space=Workspace(scope:scope,head:Pointer(revision:2,digest:digest),
                            manifest:Manifest(v:1,revision:2,parent:"",files:[]))
        let device=DesktopDevice(reviewVersion:2,tool:nil,feed:feed,label:"Test",session:session,online:true,age:1,last:nil)
        let path="desktop-requests/"+scope+"/"+feed
        let command=["op":"start","id":rejected,"session":session,"prompt":"test"]
        let body=try encode(command)
        let winner:[String:Any]=["id":other,"op":"pause-task","state":"queued","revision":digest,"created":12345]
        let conflict:[String:Any]=["v":1,"projectId":project.projectID,"scope":scope,"feed":feed,"requestId":rejected,
                                   "winner":winner,"error":"a request is pending"]
        var sends=0
        func delivery(_ value:[String:Any]?) -> Transport {
            Transport(profile:project,token:"offline") { request in
                sends+=1
                precondition(request.url?.path=="/v1/projects/"+project.projectID+"/"+path && request.httpMethod=="POST")
                let sent=try JSONDecoder().decode([String:String].self,from:request.httpBody!)
                precondition(sent==command)
                guard let value else {throw URLError(.networkConnectionLost)}
                return (try encode(value),HTTPURLResponse(url:request.url!,statusCode:409,httpVersion:nil,headerFields:nil)!)
            }
        }
        do {
            _=try await delivery(conflict).runOnDesktop(device,in:space,id:ticket,prompt:"test")
            preconditionFailure("competing action accepted")
        } catch let e as ActionConflict {
            precondition(e.message.contains("Pause task") && e.message.contains(digest.prefix(12)))
            precondition(e.message.contains("Refresh") && e.rejected==rejected && e.operation=="start")
            precondition(!e.message.contains(other) && !e.message.contains("a request is pending"))
        }
        do {
            _=try await delivery(nil).runOnDesktop(device,in:space,id:ticket,prompt:"test")
            preconditionFailure("lost response confirmed")
        } catch is URLError {}
        precondition(sends==2)
        let badRoutes:[(String,Any)]=[("projectId",id()),("scope",String(repeating:"0",count:40)),("feed",id()),
                                      ("v",2),("v",true),("requestId",id()),("error","/private/raw/error"),
                                      ("winner",NSNull()),("unreviewed",true)]
        for (key,bad) in badRoutes {
            var altered=conflict;altered[key]=bad
            do {
                _=try await delivery(altered).runOnDesktop(device,in:space,id:ticket,prompt:"test")
                preconditionFailure("unexpected accepted response")
            } catch Issue.conflict {}
        }
        let badWinners:[(String,Any)]=[("id",rejected),("id","invalid"),("op","private/branch"),("state","started"),
                                       ("revision",digest+"\n"),("revision",NSNull()),("created",-1),("label","secret")]
        for (key,bad) in badWinners {
            var row=winner;row[key]=bad
            var altered=conflict;altered["winner"]=row
            let bytes=try encode(altered)
            precondition(ActionConflict.desktop(bytes,profile:project,path:path,body:body)==nil)
        }
        let valid=try encode(conflict)
        let legacy=try encode(["error":"a request is pending","winner":winner])
        precondition(ActionConflict.desktop(legacy,profile:project,path:path,body:body)==nil)
        let status=try encode(["op":"run-status","request":command])
        precondition(ActionConflict.desktop(valid,profile:project,path:path,body:status)==nil)
        precondition(ActionConflict.desktop(valid,profile:project,path:"commands",body:body)==nil)
        precondition(ActionConflict.desktop(valid,profile:project,path:path+"/other",body:body)==nil)
        precondition(ActionConflict.desktop(valid+Data(repeating:32,count:4096),profile:project,path:path,body:body)==nil)
        var retry=conflict
        retry["error"]="revision already requested"
        retry["winner"]=["op":"retry","id":other,"state":"started","revision":digest]
        let same=try encode(["op":"retry","id":rejected,"idea":"demo","revision":digest])
        let mismatch=try encode(["op":"retry","id":rejected,"idea":"demo","revision":String(repeating:"c",count:64)])
        let retryData=try encode(retry)
        precondition(ActionConflict.desktop(retryData,profile:project,path:path,body:same)?.message.contains("already started a retry")==true)
        precondition(ActionConflict.desktop(retryData,profile:project,path:path,body:mismatch)==nil)

        let route="/projects/"+project.projectID+"/studio"
        let change:[String:Any]=["op":"pause-auto","revision":3,"requestId":rejected,"target":target]
        let head:[String:Any]=["v":1,"projectId":project.projectID,"target":target,"requestId":rejected,
                               "revision":4,"error":"private provider output"]
        let newer=try encode(head)
        let result=ActionConflict.studio(newer,path:route,body:change)
        precondition(result?.message.contains("revision 4")==true && result?.message.contains("private")==false)
        var withWinner=head
        withWinner["winner"]=["id":other,"op":"resume-auto","state":"waiting"]
        let queued=try encode(withWinner)
        precondition(ActionConflict.studio(queued,path:route,body:change)?.message.contains("Resume auto mode")==true)
        precondition(ActionConflict.studio(queued,path:route+"/jobs",body:change)==nil)
        let badHeads:[(String,Any)]=[("target",id()),("projectId",id()),("v",7),("requestId",id()),("revision",2),("revision",true),
                                     ("winner",["op":"pause-auto","id":rejected,"state":"waiting"]),
                                     ("winner",["op":"pause-workflow","id":other,"state":"waiting"]),
                                     ("winner",["op":"unknown","id":other,"state":"started"])]
        for (key,bad) in badHeads {
            var altered=withWinner;altered[key]=bad
            let bytes=try encode(altered)
            precondition(ActionConflict.studio(bytes,path:route,body:change)==nil)
        }
        print("PASS • scoped desktop and Studio conflicts, revision display, privacy and no silent resubmission")
        if let file=ProcessInfo.processInfo.environment["MAGS_TEST_CONFLICT_WIRE"] {
            try conflictWire(Data(contentsOf:URL(fileURLWithPath:file)))
        }
    }
    // Optional array of sanitized handler fixtures from both account services.
    static func conflictWire(_ data:Data) throws {
        let rows=try JSONSerialization.jsonObject(with:data) as! [[String:Any]]
        var studio=false,desktop=false
        for row in rows {
            let path=row["path"] as! String,request=row["request"] as! [String:Any]
            let reply=row["reply"] as! [String:Any]
            let bytes=try JSONSerialization.data(withJSONObject:reply)
            let conflict:ActionConflict?
            if path.hasPrefix("/v1/projects/") {
                let project=try Profile.accountProject(reply["projectId"] as! String)
                let prefix="/v1/projects/"+project.projectID+"/"
                precondition(path.hasPrefix(prefix))
                let body=try JSONSerialization.data(withJSONObject:request)
                conflict=ActionConflict.desktop(bytes,profile:project,path:String(path.dropFirst(prefix.count)),body:body)
                desktop=true
            } else {
                conflict=ActionConflict.studio(bytes,path:path,body:request)
                studio=true
            }
            guard let conflict else {preconditionFailure("unrecognized scoped conflict fixture")}
            precondition(conflict.message.contains("Refresh") && conflict.operation==request["op"] as? String)
            if let revision=reply["revision"] as? Int {precondition(conflict.message.contains("revision \(revision)"))}
            if let win=reply["winner"] as? [String:Any],let digest=win["revision"] as? String {
                precondition(conflict.message.contains(digest.prefix(12)))
            }
        }
        precondition(studio && desktop)
        print("PASS • \(rows.count) real account handler conflict replies across both paths")
    }

    static func authenticatedTraces() async throws {
        let project=try Profile.accountProject(UUID().uuidString.lowercased())
        let prefix="/projects/"+project.projectID+"/",trace=CompanionTrace()
        var parents=Set<String>(),spans=Set<String>()
        let body:[String:Any]=["op":"inspect","target":"fixture"]
        for path in ["studio","jobs","jobs/demo/status","jobs/demo/repair","jobs/demo/offer","repository"] {
            let read=path.hasSuffix("/status")
            let req=try Transport.accountRequest(prefix+path,token:"fixture",method:read ? "GET":"POST",body:read ? nil:body,trace:trace)
            let parts=req.value(forHTTPHeaderField:"traceparent")!.split(separator:"-")
            parents.insert(String(parts[1]));spans.insert(String(parts[2]))
            precondition(req.value(forHTTPHeaderField:"Authorization")=="Bearer fixture")
            if read {precondition(req.httpBody==nil)}
            else {
                let saved=try JSONSerialization.jsonObject(with:req.httpBody!) as! [String:String]
                precondition(saved==["op":"inspect","target":"fixture"])
            }
        }
        precondition(parents.count==1 && spans.count==6)
        let draft=try Draft.preview(commit:project.commit,width:32,height:32,seed:1,dress:false)
        let intents=CompanionIntents()
        var uploaded=0,submitted=0,roots=[String](),allSpans=Set<String>()
        func client()->Transport {
            Transport(profile:project,token:"fixture",intents:intents) {req in
                let url=req.url!,parts=req.value(forHTTPHeaderField:"traceparent")!.split(separator:"-")
                roots.append(String(parts[1]))
                precondition(allSpans.insert(String(parts[2])).inserted)
                let reply:Data
                if url.path.contains("/objects/") {
                    uploaded+=1
                    precondition(req.httpBody==draft.payload)
                    reply=try JSONSerialization.data(withJSONObject:["digest":draft.payload!.digest])
                }else if url.path.hasSuffix("/commands") {
                    submitted+=1
                    let saved=try JSONSerialization.jsonObject(with:req.httpBody!) as! NSDictionary
                    let expected=try JSONSerialization.jsonObject(with:JSONEncoder().encode(draft.command)) as! NSDictionary
                    precondition(saved==expected)
                    if submitted==1 {throw URLError(.networkConnectionLost)}
                    let job=Job(id:draft.command.job,state:"queued",commit:project.commit,input:draft.command.input!,
                                revision:1,index:0,plan:draft.command.plan!,outputs:[])
                    reply=try JSONEncoder().encode(Event(seq:1,type:"submit",job:job))
                }else{
                    precondition(url.path.contains("/repository/"))
                    reply=Data("{}".utf8)
                }
                return (reply,HTTPURLResponse(url:url,statusCode:200,httpVersion:nil,headerFields:nil)!)
            }
        }
        do {try await client().deliver(draft);preconditionFailure("Missing dropped reply")} catch is URLError {}
        try await client().deliver(draft)
        precondition(uploaded==2 && submitted==2 && roots.count==4 && Set(roots).count==1)
        _=try await client().repository(scope:project.commit,query:["action":"info"])
        _=try await client().repository(scope:project.commit,query:["action":"live","after":0])
        precondition(Set(roots).count==3 && allSpans.count==6)
        let external=Profile(api:"https://mags-test.example.workers.dev",origin:"https://test.auth.us-east-1.amazoncognito.com",
                             clientId:"abcde123",commit:project.commit)
        let other=Transport(profile:external,token:"fixture") {req in
            precondition(req.value(forHTTPHeaderField:"traceparent")==nil)
            return (Data("{}".utf8),HTTPURLResponse(url:req.url!,statusCode:200,httpVersion:nil,headerFields:nil)!)
        }
        _=try await other.repository(scope:project.commit,query:["action":"info"])
        print("PASS • authenticated account jobs, Studio and repository requests preserve command bytes and retry identity")
    }
}
#endif
