import Foundation
import SwiftUI

@MainActor final class Studio:ObservableObject {
    @Published var profile:Profile?
    @Published var paired=false
    @Published var workspaceName=""
    @Published var space:Workspace?
    @Published var snapshot=Snapshot()
    @Published var busy=false
    @Published var syncing=false
    @Published var note:String?
    @Published var last:Date?
    @Published var conflict=false
    private let login=SignIn()
    private var journal:Journal?
    private var credentials:Credential?
    private var timer:Task<Void,Never>?
    private var generation=UUID()
    private var refresh:Task<Credential,Error>?
    private var profileKey:String { "MAGS.connection" }

    init(){
        if let raw=UserDefaults.standard.data(forKey:profileKey),
           let saved=try? JSONDecoder().decode(Profile.self,from:raw).checked() {
            profile=saved
            workspaceName=UserDefaults.standard.string(forKey:saved.namespace) ?? ""
            if let token=KeyStore.load(saved.namespace) {
                do { try activate(saved,token) } catch { note=error.localizedDescription }
            }
        }
    }
    var jobs:[Job] { snapshot.recent.compactMap { snapshot.jobs[$0] } }
    var ready:[Job] { jobs.filter { $0.state=="review" } }
    func importProfile(_ url:URL) throws {
        guard !paired,!busy else { throw Issue.busy }
        let scoped=url.startAccessingSecurityScopedResource()
        defer { if scoped {url.stopAccessingSecurityScopedResource()} }
        guard (try url.resourceValues(forKeys:[.fileSizeKey]).fileSize ?? Int.max)<65536 else { throw Issue.invalid }
        let bytes=try Data(contentsOf:url)
        guard var fields=try JSONSerialization.jsonObject(with:bytes) as? [String:Any] else { throw Issue.invalid }
        if let mobile=fields["mobileClientId"] { fields["clientId"]=mobile }
        let config=try JSONDecoder().decode(Profile.self,from:JSONSerialization.data(withJSONObject:fields)).checked()
        profile=config
        workspaceName=UserDefaults.standard.string(forKey:config.namespace) ?? ""
        note=nil
    }
    private func activate(_ p:Profile,_ grant:Credential) throws {
        var dir=try FileManager.default.url(for:.applicationSupportDirectory,in:.userDomainMask,appropriateFor:nil,create:true)
            .appendingPathComponent("MAGS",isDirectory:true)
        try FileManager.default.createDirectory(at:dir,withIntermediateDirectories:true)
        var options=URLResourceValues()
        options.isExcludedFromBackup=true
        try dir.setResourceValues(options)
        let key=Data((p.namespace+"|"+grant.subject).utf8).digest
        let store=Journal(file:dir.appendingPathComponent(key+".json"))
        snapshot=try store.load()
        journal=store
        credentials=grant
        paired=true
    }
    func connect() async {
        guard let p=profile,!busy else { return }
        busy=true
        defer { busy=false }
        do {
            _ = try Workspace.scope(for:workspaceName)
            let grant=try await login.login(p)
            try KeyStore.save(grant,key:p.namespace)
            try activate(p,grant)
            UserDefaults.standard.set(try JSONEncoder().encode(p),forKey:profileKey)
            UserDefaults.standard.set(workspaceName,forKey:p.namespace)
            monitor(true)
        } catch { note=error.localizedDescription }
    }
    func signOut() {
        guard !busy,!syncing,let p=profile else { return }
        do { try KeyStore.delete(p.namespace) } catch { note=error.localizedDescription;return }
        monitor(false)
        refresh?.cancel();refresh=nil
        generation=UUID()
        paired=false; credentials=nil; journal=nil; space=nil; last=nil; note=nil; conflict=false
        snapshot=Snapshot()
    }
    func client() async throws -> Transport {
        guard let p=profile,let grant=credentials else { throw Issue.account }
        if grant.expires.timeIntervalSinceNow>60 { return Transport(profile:p,token:grant.access) }
        let id=generation
        if let refresh {
            let fresh=try await refresh.value
            guard id==generation else { throw Issue.account }
            return Transport(profile:p,token:fresh.access)
        }
        let request=Task {
            let fresh=try await login.renew(p,old:grant)
            guard id==generation,fresh.subject==grant.subject else { throw Issue.account }
            try KeyStore.save(fresh,key:p.namespace)
            credentials=fresh
            return fresh
        }
        refresh=request
        defer { if id==generation { refresh=nil } }
        let fresh=try await request.value
        guard id==generation else { throw Issue.account }
        return Transport(profile:p,token:fresh.access)
    }
    func monitor(_ on:Bool){
        timer?.cancel()
        guard on,paired else { return }
        timer=Task { [weak self] in
            var delay=10
            while !Task.isCancelled {
                guard let self else { return }
                await self.sync()
                delay=self.note==nil ? 15 : min(120,delay*2)
                try? await Task.sleep(for:.seconds(delay))
            }
        }
    }
    private func save(_ next:Snapshot) throws {
        guard let journal else { throw Issue.account }
        try journal.save(next)
        snapshot=next
    }
    func queue(_ draft:Draft) async {
        do {
            try save(snapshot.enqueue(draft))
            await sync()
        } catch { note=error.localizedDescription }
    }
    func discardStale() async {
        guard conflict,!syncing,!snapshot.outbox.isEmpty else { return }
        var next=snapshot
        next.outbox.removeFirst()
        do { try save(next);conflict=false;await sync() } catch { note=error.localizedDescription }
    }
    private func pull(_ api:Transport) async throws {
        while true {
            let page=try await api.events(after:snapshot.cursor)
            try Task.checkCancellation()
            if !page.isEmpty { try save(snapshot.applying(page)) }
            if page.count<100 { return }
        }
    }
    func sync() async {
        guard paired,!syncing else { return }
        syncing=true
        defer { syncing=false }
        do {
            let api=try await client()
            try await pull(api)
            while let first=snapshot.outbox.first {
                do { try await api.deliver(first) }
                catch Issue.conflict { conflict=true;throw Issue.conflict }
                try Task.checkCancellation()
                var next=snapshot
                next.outbox.removeFirst()
                try save(next)
                conflict=false
            }
            try await pull(api)
            let latest=try await api.workspace(named:workspaceName)
            try Task.checkCancellation()
            if let old=space,latest.head.revision<old.head.revision ||
                (latest.head.revision==old.head.revision && latest.head.digest != old.head.digest) { throw Issue.invalid }
            space=latest
            last=Date()
            note=nil
        } catch is CancellationError { }
          catch { if !Task.isCancelled { note=error.localizedDescription } }
    }
}
