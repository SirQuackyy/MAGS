import Foundation

// A workspace hash can be identical across accounts. Only a successful
// registration for this installation can associate an alert with a screen.
struct AlertDestination:Identifiable,Sendable {
    let id=UUID()
    let kind:String
    let scope:String
    let job:String?
    let source:String?
    let action:String
    let route:String?
    init?(payload:[AnyHashable:Any],action:String){
        guard let scope=payload["scope"] as? String,scope.isRef,
              let kind=payload["kind"] as? String,kind.isLabel else{return nil}
        self.kind=kind;self.scope=scope;self.action=action
        let marker=payload["alertRoute"] as? String
        route=marker?.isDigest==true ? marker:nil
        job=payload["job"] as? String
        source=payload["source"] as? String
        if let job,!job.isLabel{return nil}
        if let source,UUID(uuidString:source)?.uuidString.lowercased() != source{return nil}
    }
}

struct AlertEnrollment:Codable,Equatable {
    // DeviceInbox already binds the service, subject, project, scope and
    // installation. Persist only a fingerprint and a random nonce, never
    // the APNs token, notification content or an actionable receipt.
    let fingerprint,nonce:String
    let inboxKey:String?
    static func key(inbox:DeviceInbox,token:String)->String {
        Data(("mags-alert-enrollment-v1|"+inbox.url.lastPathComponent+"|"+token).utf8).digest
    }
    static func select(_ key:String,previous:Self?,inbox:DeviceInbox?=nil)->Self {
        let nonce:String
        if let previous,previous.fingerprint==key,
           UUID(uuidString:previous.nonce)?.uuidString.lowercased()==previous.nonce {nonce=previous.nonce}
        else {nonce=UUID().uuidString.lowercased()}
        return Self(fingerprint:key,nonce:nonce,inboxKey:inbox.map(AlertRemovalQueue.key))
    }
    func removalNonce(for inbox:DeviceInbox,token:String?)->String? {
        guard UUID(uuidString:nonce)?.uuidString.lowercased()==nonce else{return nil}
        if inboxKey==AlertRemovalQueue.key(inbox){return nonce}
        if inboxKey==nil,let token,fingerprint==Self.key(inbox:inbox,token:token){return nonce}
        return nil
    }
}

struct AlertBinding:Equatable {
    let fingerprint,scope,route:String
    func accepts(_ link:AlertDestination,current:String?,scope active:String?)->Bool {
        fingerprint==current && scope==active && link.scope==scope && route.isDigest && link.route==route
    }
}

struct AlertRemovalQueue {
    private static let storageKey="push.removals.v3"
    private let defaults:UserDefaults

    init(_ defaults:UserDefaults = .standard){self.defaults=defaults}

    static func key(_ inbox:DeviceInbox)->String {
        Data(("mags-alert-removal-v2|"+inbox.url.lastPathComponent).utf8).digest
    }
    private var entries:[String:String] {defaults.dictionary(forKey:Self.storageKey) as? [String:String] ?? [:]}
    func nonce(for inbox:DeviceInbox)->String? {
        guard let nonce=entries[Self.key(inbox)],UUID(uuidString:nonce)?.uuidString.lowercased()==nonce else{return nil}
        return nonce
    }
    func enqueue(_ nonce:String,for inbox:DeviceInbox){
        var pending=entries
        pending[Self.key(inbox)]=nonce
        defaults.set(pending,forKey:Self.storageKey)
    }
    func remove(for inbox:DeviceInbox,matching nonce:String?=nil){
        var pending=entries
        let key=Self.key(inbox)
        if let nonce,pending[key] != nonce{return}
        if pending.removeValue(forKey:key) != nil {defaults.set(pending,forKey:Self.storageKey)}
    }
}

#if !ALERT_BINDING_TEST
import SwiftUI
import UserNotifications
import UIKit

@MainActor final class PhoneAlerts:NSObject,UIApplicationDelegate,ObservableObject,UNUserNotificationCenterDelegate {
    @Published var destination:AlertDestination?
    @Published private(set) var foregroundHint:AlertDestination?
    @Published var permission:UNAuthorizationStatus = .notDetermined
    @Published var lockScreen=false
    @Published var enabled=UserDefaults.standard.bool(forKey:"push.enabled")
    @Published var registered:String?
    @Published var progress:String?
    @Published var testResult:String?
    @Published var sendingTest=false
    @Published var revision=0
    @Published var reviews:Bool=UserDefaults.standard.object(forKey:"push.reviews") as? Bool ?? true
    @Published var failures:Bool=UserDefaults.standard.object(forKey:"push.failures") as? Bool ?? true
    @Published var completions:Bool=UserDefaults.standard.object(forKey:"push.completions") as? Bool ?? true
    @Published var activity:Bool=UserDefaults.standard.object(forKey:"push.activity") as? Bool ?? true
    @Published var sound:Bool=UserDefaults.standard.object(forKey:"push.sound") as? Bool ?? true
    private var token:String?
    private weak var enrollment:Studio?
    private var device:String {CompanionIdentity.installation}
    private let epochKey="push.enrollment.v1"
    @Published private(set) var binding:AlertBinding?
    private func invalidate(){
        binding=nil;registered=nil;foregroundHint=nil
    }
    func accepts(_ link:AlertDestination,in studio:Studio)->Bool {
        guard enabled,studio.paired,enrollment===studio,let token,let scope=studio.space?.scope,
              scope==registered,let inbox=studio.deviceInbox(scope),let binding else{return false}
        return binding.accepts(link,current:AlertEnrollment.key(inbox:inbox,token:token),scope:scope)
    }
    func application(_ application:UIApplication,didFinishLaunchingWithOptions options:[UIApplication.LaunchOptionsKey:Any]?=nil)->Bool {
        let center=UNUserNotificationCenter.current()
        center.delegate=self
        func action(_ key:String,_ label:String)->UNNotificationAction{
            UNNotificationAction(identifier:key,title:label,options:[.foreground,.authenticationRequired])
        }
        func category(_ key:String,_ first:UNNotificationAction)->UNNotificationCategory{
            UNNotificationCategory(identifier:key,actions:[first,action("history","Recent activity")],intentIdentifiers:[],options:[])
        }
        center.setNotificationCategories([
            category("MAGS_PICKUP",action("pickup","Pick up in cloud")),
            category("MAGS_TRANSFER",action("transfer","Choose desktop")),
            category("MAGS_REVIEW",action("review","Review request")),
            category("MAGS_DEVICE",action("devices","View devices")),
            category("MAGS_ACTIVITY",action("workflow","View progress"))
        ])
        return true
    }
    func application(_ application:UIApplication,didRegisterForRemoteNotificationsWithDeviceToken data:Data){
        guard enabled else{return}
        let next=data.map{String(format:"%02x",$0)}.joined()
        if token != next {invalidate();token=next;revision+=1}
    }
    func application(_ application:UIApplication,didFailToRegisterForRemoteNotificationsWithError error:Error){
        token=nil;invalidate();progress="Apple registration failed. Check your connection and try again."
    }
    nonisolated func userNotificationCenter(_ center:UNUserNotificationCenter,willPresent notification:UNNotification,
                                             withCompletionHandler completion:@escaping (UNNotificationPresentationOptions)->Void){
        let data=notification.request.content.userInfo
        let hint=AlertDestination(payload:data,action:"")
        Task { @MainActor in
            guard let hint,let studio=self.enrollment,self.accepts(hint,in:studio) else{completion([]);return}
            self.foregroundHint=hint
            completion([.banner,.list,.sound])
        }
    }
    nonisolated func userNotificationCenter(_ center:UNUserNotificationCenter,didReceive response:UNNotificationResponse,
                                             withCompletionHandler completion:@escaping ()->Void){
        let data=response.notification.request.content.userInfo
        if [UNNotificationDefaultActionIdentifier,"pickup","transfer","review","devices","history","workflow"].contains(response.actionIdentifier),
           let link=AlertDestination(payload:data,action:response.actionIdentifier) {
            // A cold launch may precede registration. The landing sheet is
            // inert until a live receipt for the active Studio matches.
            Task { @MainActor in self.destination=link;completion() }
        }else{completion()}
    }
    func inspect() async {
        let settings=await UNUserNotificationCenter.current().notificationSettings()
        permission=settings.authorizationStatus
        lockScreen=settings.lockScreenSetting == .enabled
    }
    func turnOn() async {
        do {
            let granted=try await UNUserNotificationCenter.current().requestAuthorization(options:[.alert,.sound])
            await inspect()
            guard granted else{progress="Allow notifications in iPhone Settings.";return}
            enabled=true;UserDefaults.standard.set(true,forKey:"push.enabled")
            progress="Connecting to Apple…";revision+=1
        }catch{progress="Couldn’t request permission. Try again."}
    }
    func changed(){
        let d=UserDefaults.standard
        d.set(activity,forKey:"push.activity")
        d.set(reviews,forKey:"push.reviews");d.set(failures,forKey:"push.failures")
        d.set(completions,forKey:"push.completions");d.set(sound,forKey:"push.sound")
        registered=nil;revision+=1
    }
    func turnOff(_ studio:Studio) async {
        let d=UserDefaults.standard
        if let scope=studio.space?.scope,let inbox=studio.deviceInbox(scope),
           let data=d.data(forKey:epochKey),let enrolled=try? JSONDecoder().decode(AlertEnrollment.self,from:data),
           let nonce=enrolled.removalNonce(for:inbox,token:token) {
            AlertRemovalQueue(d).enqueue(nonce,for:inbox)
        }
        enabled=false;token=nil;invalidate();destination=nil;progress=nil;testResult=nil
        d.removeObject(forKey:epochKey)
        // Earlier pending flags did not identify the exact enrollment.
        d.removeObject(forKey:"push.removePending")
        d.removeObject(forKey:"push.removals.v2")
        d.set(false,forKey:"push.enabled")
        UIApplication.shared.unregisterForRemoteNotifications()
        UNUserNotificationCenter.current().removeAllDeliveredNotifications()
        await remove(studio)
    }
    private func remove(_ studio:Studio) async {
        let pending=AlertRemovalQueue()
        guard let scope=studio.space?.scope,let inbox=studio.deviceInbox(scope),
              let nonce=pending.nonce(for:inbox) else{return}
        let version=revision,foreground=studio.foregroundEpoch,wasEnabled=enabled
        func current()->Bool {
            !Task.isCancelled && enabled==wasEnabled && studio.paired && enrollment===studio &&
            revision==version && foreground==studio.foregroundEpoch &&
            studio.space?.scope==scope && studio.deviceInbox(scope)?.url==inbox.url
        }
        do {
            let api=try await studio.client()
            guard current(),pending.nonce(for:inbox)==nonce else{return}
            try await api.disableNotificationEnrollment(scope:scope,device:device,routeNonce:nonce)
            guard current() else{return}
            let defaults=UserDefaults.standard
            if let data=defaults.data(forKey:epochKey),
               let epoch=try? JSONDecoder().decode(AlertEnrollment.self,from:data),
               epoch.removalNonce(for:inbox,token:token)==nonce {
                defaults.removeObject(forKey:epochKey)
            }
            pending.remove(for:inbox,matching:nonce)
            progress=nil
        } catch {
            guard current() else{return}
            progress=wasEnabled ? "Finishing the previous alert removal. Reconnect to retry." :
                                  "Off on this iPhone. Server removal will retry when connected."
        }
    }
    func refresh(_ studio:Studio) async {
        guard !Task.isCancelled,studio.paired else{return}
        if enrollment !== studio {
            // A workspace name, hence its scope hash, can be the same under
            // two different accounts. Never inherit the old registration.
            enrollment=studio;invalidate();progress=nil;testResult=nil
        }
        let version=revision,foreground=studio.foregroundEpoch
        await inspect()
        guard !Task.isCancelled,studio.paired,enrollment===studio,version==revision,foreground==studio.foregroundEpoch else{return}
        if !enabled {
            await remove(studio)
            return
        }
        if permission == .denied {await turnOff(studio);return}
        guard let scope=studio.space?.scope,let inbox=studio.deviceInbox(scope) else{return}
        if registered != scope {invalidate();testResult=nil}
        let pending=AlertRemovalQueue()
        if pending.nonce(for:inbox) != nil {
            await remove(studio)
            guard !Task.isCancelled,enabled,studio.paired,enrollment===studio,version==revision,
                  foreground==studio.foregroundEpoch,studio.deviceInbox(scope)?.url==inbox.url,
                  pending.nonce(for:inbox)==nil else{return}
        }
        UIApplication.shared.registerForRemoteNotifications()
        guard let token else {progress="Waiting for Apple registration…";return}
        do{
            let api=try await studio.client()
            try Task.checkCancellation()
            guard enabled,studio.paired,enrollment===studio,version==revision,self.token==token,
                  foreground==studio.foregroundEpoch,scope==studio.space?.scope,studio.deviceInbox(scope)?.url==inbox.url else{return}
            let defaults=UserDefaults.standard
            let previous=defaults.data(forKey:epochKey).flatMap{try? JSONDecoder().decode(AlertEnrollment.self,from:$0)}
            let epoch=AlertEnrollment.select(AlertEnrollment.key(inbox:inbox,token:token),previous:previous,inbox:inbox)
            if epoch != previous {defaults.set(try JSONEncoder().encode(epoch),forKey:epochKey)}
            let route=try await api.notificationRegistration(scope:scope,device:device,token:token,routeNonce:epoch.nonce,
                                                             reviews:reviews,failures:failures,completions:completions,sound:sound,activity:activity)
            guard !Task.isCancelled,enabled,scope==studio.space?.scope,studio.paired,
                  enrollment===studio,version==revision,foreground==studio.foregroundEpoch,self.token==token,studio.deviceInbox(scope)?.url==inbox.url else{return}
            binding=route.map{AlertBinding(fingerprint:epoch.fingerprint,scope:scope,route:$0)}
            registered=scope
            progress=route==nil ? "Alerts are on. Update the service to open a task from an alert.":nil
        }catch{
            guard !Task.isCancelled,enabled,studio.paired,enrollment===studio,version==revision,
                  foreground==studio.foregroundEpoch,scope==studio.space?.scope,
                  self.token==token,studio.deviceInbox(scope)?.url==inbox.url else{return}
            invalidate()
            if case Issue.server(503)=error {progress="Alert delivery is unavailable for this build. Reconnect when the service is ready."}
            else {progress="Couldn’t save alerts for this workspace. Reconnect and try again."}
        }
    }
    func test(_ studio:Studio,check:Bool=false) async {
        guard !sendingTest,enabled,studio.paired,enrollment===studio,let scope=studio.space?.scope,
              scope==registered,let inbox=studio.deviceInbox(scope) else{return}
        let version=revision,foreground=studio.foregroundEpoch
        func current()->Bool {
            !Task.isCancelled && studio.paired && enrollment===studio && enabled &&
            version==revision && foreground==studio.foregroundEpoch &&
            studio.space?.scope==scope && studio.deviceInbox(scope)?.url==inbox.url
        }
        sendingTest=true
        defer{sendingTest=false}
        do {
            let api=try await studio.client()
            guard current() else{return}
            let state=try await api.notificationSettings(scope:scope,device:device,op:check ? "status":"test")
            guard current() else{return}
            switch state {
            case "queued","sending":testResult="Test queued. Lock your iPhone now. The service sends it in about 10 seconds."
            case "accepted":testResult="Apple accepted the test. If it didn’t appear, check Lock Screen, Focus and Scheduled Summary."
            case "retry":testResult="Delivery is delayed. The service will try again."
            case "on":testResult="Ready to send a test."
            case "auth":testResult="The service could not authenticate with Apple. Check the notification service configuration."
            case "invalid":registered=nil;testResult="Apple rejected this registration. Reconnecting…";revision+=1
            default:testResult="Delivery failed. Reconnect notifications and retry."
            }
        } catch {
            guard current() else{return}
            switch error {
            case Issue.server(429):testResult="Wait 20 seconds between tests."
            case Issue.conflict:registered=nil;testResult="This registration expired. Reconnecting…";revision+=1
            case Issue.server(503):testResult="Alert delivery is unavailable for this build."
            default:testResult="Couldn’t reach this registration. Reconnect and try again."
            }
        }
    }
}

struct NotificationPreferences:View {
    @EnvironmentObject var studio:Studio
    @EnvironmentObject var alerts:PhoneAlerts
    @Environment(\.openURL) private var openURL
    var body:some View {
        List {
            Section {
                NavigationLink { ReviewCenter() } label:{
                    VStack(alignment:.leading,spacing:8) {
                        HStack {StudioMark(size:23);Text("MAGS").font(.caption.bold());Spacer();Text("Preview").font(.caption).foregroundStyle(Color.quiet)}
                        Text("Blueprint ready").font(.headline)
                        Text("Open MAGS to review the plan before work starts.").font(.subheadline).foregroundStyle(Color.quiet)
                    }.padding(.vertical,6)
                }
            }.listRowBackground(Color.edge)
            Section {
                Label(alerts.enabled && alerts.registered==studio.space?.scope && alerts.registered != nil ? "Connected to \(studio.workspaceName)" :
                        alerts.enabled ? "Connecting…" : "Notifications off",systemImage:alerts.enabled ? "bell.badge.fill":"bell.slash")
                    .font(.headline)
                if alerts.permission == .denied {
                    Text("Allow MAGS notifications in Settings, then return here to connect this workspace.")
                }else if !alerts.enabled {
                    Button("Enable notifications"){Task{await alerts.turnOn()}}.disabled(studio.space==nil)
                }
                if let message=alerts.progress {Text(message).font(.footnote).foregroundStyle(.secondary)}
                if alerts.enabled && !alerts.lockScreen {Text("Lock Screen is off in iPhone Settings.").foregroundStyle(.orange)}
                Button("Open iPhone notification settings"){
                    if let url=URL(string:UIApplication.openNotificationSettingsURLString){openURL(url)}
                }
            } footer: {
                Text("Alerts follow the workspace you open on this iPhone. Desktop alerts require a connected computer. Cloud jobs can notify you while it’s off.")
            }
            if alerts.enabled {
                Section {
                    Toggle("Devices, queues, starts and handoffs",isOn:$alerts.activity)
                    Toggle("Reviews and approvals",isOn:$alerts.reviews)
                    Toggle("Failures",isOn:$alerts.failures)
                    Toggle("Finished jobs and runs",isOn:$alerts.completions)
                    Toggle("Play sound",isOn:$alerts.sound)
                } header:{Text("Alert me about")} footer:{
                    Text("Touch and hold an alert for options. Actions open the current task for confirmation. Prompts, source files and tool arguments stay off the lock screen. Tap to open MAGS and review before deciding.")
                }
                .onChange(of:[alerts.reviews,alerts.failures,alerts.completions,alerts.sound,alerts.activity]){_,_ in alerts.changed()}
                NavigationLink("Recent activity"){ServiceActivity()}
                Section("Delivery") {
                    Button("Send test in 10 seconds"){Task{await alerts.test(studio)}}
                        .disabled(alerts.sendingTest || alerts.registered==nil || alerts.registered != studio.space?.scope)
                    if let text=alerts.testResult {
                        Text(text).font(.callout)
                        Button("Check test status"){Task{await alerts.test(studio,check:true)}}.disabled(alerts.sendingTest)
                    }
                    Button("Reconnect notifications"){alerts.revision+=1}
                    Button("Turn off on this iPhone",role:.destructive){Task{await alerts.turnOff(studio)}}
                }
            }
        }
        .scrollContentBackground(.hidden).background(Color.ink)
        .navigationTitle("Notifications")
        .navigationBarTitleDisplayMode(.inline)
        .task {await alerts.inspect()}
    }
}

struct AlertLanding:View {
    let route:AlertDestination
    @EnvironmentObject var studio:Studio
    @EnvironmentObject var alerts:PhoneAlerts
    @Environment(\.dismiss) var dismiss
    private var allowed:Bool {alerts.accepts(route,in:studio)}
    var body:some View {
        NavigationStack {
            Group {
                if studio.space==nil {ProgressView("Loading workspace…")}
                else if !allowed {
                    if alerts.enabled,route.route != nil,alerts.registered==nil,route.scope==studio.space?.scope {
                        VStack(spacing:12) {
                            if let message=alerts.progress {Text(message).multilineTextAlignment(.center)}
                            else {ProgressView("Verifying this alert…")}
                            Button("Reconnect notifications"){alerts.revision+=1}
                        }.padding()
                    }else {
                        ContentUnavailableView("Alert no longer linked",systemImage:"bell.slash",description:Text("Check Recent activity in the account and project that received this alert."))
                    }
                }else if route.action=="history" {ServiceActivity()}
                else if route.action=="devices" || ["macOnline","macOffline","phoneOnline","phoneOffline"].contains(route.kind) {
                    List {DesktopControlSection(reviewsOnly:false);NavigationLink("Recent activity"){ServiceActivity()}}.navigationTitle("Devices")
                }else if route.kind=="interrupted" {InterruptedTasks(source:route.source)}
                else if route.kind=="test" { NotificationPreferences() }
                else if route.kind.hasPrefix("mac") || ["merged","mergeBlocked","returned","requestExpired","toDesktop"].contains(route.kind) {RunsHome()}
                else if let id=route.job,route.action != "review" {
                    if let job=studio.snapshot.jobs[id],job.belongs(to:route.scope){
                        if route.action=="transfer" && job.mayTransfer {DesktopTransfer(job:job)}
                        else {Detail(id:id)}
                    }
                    else {ContentUnavailableView("Waiting for the job",systemImage:"arrow.triangle.2.circlepath",description:Text("Check your connection and refresh Studio if this result hasn’t synced."))}
                }else{ReviewCenter()}
            }
            .toolbar {ToolbarItem(placement:.cancellationAction){Button("Close"){dismiss()}}}
        }
        .id(allowed)
        .task(id:allowed) {
            guard !Task.isCancelled,allowed else{return}
            await studio.receivedActivity(scope:route.scope,kind:route.kind)
            guard !Task.isCancelled,allowed else{return}
            await studio.sync()
            guard !Task.isCancelled,allowed else{return}
            await studio.refreshReviewIndex()
        }
    }
}

struct ServiceActivity:View {
    @EnvironmentObject var studio:Studio
    @State private var items=[ActivityNotice]()
    @State private var error=false
    @State private var loaded=false
    private let names=[
        "macOnline":"Desktop connected","macOffline":"Desktop offline","phoneOnline":"Companion connected",
        "phoneOffline":"Companion inactive","macStarted":"Desktop work started","macDone":"Desktop workflow finished",
        "macPaused":"Desktop work paused","macFailed":"Desktop workflow failed","macQueued":"Desktop work queued",
        "macStopped":"Desktop work stopped","toCloud":"Picked up in cloud","toDesktop":"Sent to desktop",
        "returned":"Returned to desktop","interrupted":"Work interrupted","requestExpired":"Check desktop request",
        "mergeBlocked":"Merge blocked","merged":"Workflow merged","tool":"Tool approval requested",
        "blueprint":"Plan ready","asset":"Asset review","recovery":"Review saved files","merge":"Merge review"
    ]
    var body:some View {
        List {
            if error {Label("Couldn’t refresh activity. Pull down to retry.",systemImage:"wifi.exclamationmark")}
            if !loaded && !error {ProgressView()}
            if loaded && items.isEmpty {Text("No recent activity in this workspace.")}
            ForEach(Array(items.enumerated()),id:\.offset){ _,item in
                NavigationLink {
                    if let id=item.job,studio.snapshot.jobs[id]?.belongs(to:studio.space?.scope)==true {Detail(id:id)}
                    else if item.kind=="interrupted" {InterruptedTasks(source:item.source)}
                    else if item.kind.hasPrefix("phone") || ["macOnline","macOffline"].contains(item.kind){
                        List {DesktopControlSection(reviewsOnly:false)}.navigationTitle("Devices")
                    }else if ["asset","blueprint","tool","merge","review","recovery"].contains(item.kind){ReviewCenter()}
                    else {RunsHome()}
                } label:{
                    VStack(alignment:.leading,spacing:5){
                        Text(names[item.kind] ?? item.kind.capitalized).font(.headline)
                        Text(origin(item)).font(.caption).foregroundStyle(.secondary)
                        Text(Date(timeIntervalSince1970:Double(item.created)/1000),format:.dateTime.month().day().hour().minute()).font(.caption2)
                    }
                }
            }
        }
        .navigationTitle("Recent activity")
        .task(id:studio.space?.scope){items=[];loaded=false;await refresh()}
        .refreshable{await refresh()}
    }
    private func origin(_ item:ActivityNotice)->String {
        if item.source=="cloud" {return "Cloud · "+String(item.job?.suffix(8) ?? "")}
        if item.kind.hasPrefix("phone"){return (item.source==CompanionIdentity.installation ? "This phone · " : "Phone · ")+item.source.prefix(4).uppercased()}
        return studio.desktopName(item.source)
    }
    private func refresh() async {
        guard let base=studio.space else{return}
        do {
            guard let store=studio.deviceInbox(base.scope) else{return}
            if items.isEmpty{items=store.read().items}
            let latest=try await studio.client().inbox(store,in:base)
            guard !Task.isCancelled,studio.space?.scope==base.scope,studio.deviceInbox(base.scope)?.url==store.url else{return}
            items=latest;loaded=true;error=false
        }catch{if !Task.isCancelled {self.error=true}}
    }
}
#endif
