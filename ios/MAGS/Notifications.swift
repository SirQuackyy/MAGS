import SwiftUI
import UserNotifications
import UIKit

struct AlertDestination:Identifiable {
    let id=UUID()
    let kind:String
    let scope:String
    let job:String?
}

@MainActor final class PhoneAlerts:NSObject,UIApplicationDelegate,ObservableObject,UNUserNotificationCenterDelegate {
    @Published var destination:AlertDestination?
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
    @Published var sound:Bool=UserDefaults.standard.object(forKey:"push.sound") as? Bool ?? true
    private var token:String?
    private var device:String {
        let defaults=UserDefaults.standard
        if let id=defaults.string(forKey:"push.installation"){return id}
        let id=UUID().uuidString.lowercased()
        defaults.set(id,forKey:"push.installation")
        return id
    }
    func application(_ application:UIApplication,didFinishLaunchingWithOptions options:[UIApplication.LaunchOptionsKey:Any]?=nil)->Bool {
        UNUserNotificationCenter.current().delegate=self
        return true
    }
    func application(_ application:UIApplication,didRegisterForRemoteNotificationsWithDeviceToken data:Data){
        guard enabled else{return}
        let next=data.map{String(format:"%02x",$0)}.joined()
        if token != next {token=next;revision+=1}
    }
    func application(_ application:UIApplication,didFailToRegisterForRemoteNotificationsWithError error:Error){
        token=nil;registered=nil;progress="Apple registration failed. Check your connection and try again."
    }
    nonisolated func userNotificationCenter(_ center:UNUserNotificationCenter,willPresent notification:UNNotification,
                                             withCompletionHandler completion:@escaping (UNNotificationPresentationOptions)->Void){
        completion([.banner,.list,.sound])
    }
    nonisolated func userNotificationCenter(_ center:UNUserNotificationCenter,didReceive response:UNNotificationResponse,
                                             withCompletionHandler completion:@escaping ()->Void){
        let data=response.notification.request.content.userInfo
        if response.actionIdentifier==UNNotificationDefaultActionIdentifier,let scope=data["scope"] as? String,scope.isRef,
           let kind=data["kind"] as? String {
            let link=AlertDestination(kind:kind,scope:scope,job:data["job"] as? String)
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
        d.set(reviews,forKey:"push.reviews");d.set(failures,forKey:"push.failures")
        d.set(completions,forKey:"push.completions");d.set(sound,forKey:"push.sound")
        registered=nil;revision+=1
    }
    func turnOff(_ studio:Studio) async {
        let d=UserDefaults.standard
        enabled=false;token=nil;registered=nil;progress=nil;testResult=nil
        d.set(false,forKey:"push.enabled");d.set(true,forKey:"push.removePending")
        UIApplication.shared.unregisterForRemoteNotifications()
        UNUserNotificationCenter.current().removeAllDeliveredNotifications()
        await remove(studio)
    }
    private func remove(_ studio:Studio) async {
        guard let scope=studio.space?.scope ?? (try? Workspace.scope(for:studio.workspaceName)) else{return}
        do {
            let api=try await studio.client()
            guard !enabled else{return}
            _=try await api.notificationSettings(scope:scope,device:device,op:"disable")
            UserDefaults.standard.set(false,forKey:"push.removePending")
            progress=nil
        }catch{progress="Off on this iPhone. Server removal will retry when connected."}
    }
    func refresh(_ studio:Studio) async {
        await inspect()
        guard !Task.isCancelled else{return}
        if !enabled {
            if UserDefaults.standard.bool(forKey:"push.removePending"){await remove(studio)}
            return
        }
        if permission == .denied {await turnOff(studio);return}
        guard let scope=studio.space?.scope else{return}
        UIApplication.shared.registerForRemoteNotifications()
        guard let token else {progress="Waiting for Apple registration…";return}
        do{
            let api=try await studio.client()
            try Task.checkCancellation()
            let state=try await api.notificationSettings(scope:scope,device:device,op:"register",token:token,
                                                          reviews:reviews,failures:failures,completions:completions,sound:sound)
            guard !Task.isCancelled,enabled,scope==studio.space?.scope,state=="on" else{return}
            UserDefaults.standard.set(false,forKey:"push.removePending")
            registered=scope;progress=nil
        }catch{
            guard !Task.isCancelled else{return}
            registered=nil;progress="Couldn’t save alerts for this workspace. Reconnect and try again."
        }
    }
    func test(_ studio:Studio,check:Bool=false) async {
        guard !sendingTest,let scope=studio.space?.scope,scope==registered else{return}
        sendingTest=true
        defer{sendingTest=false}
        do {
            let api=try await studio.client()
            let state=try await api.notificationSettings(scope:scope,device:device,op:check ? "status":"test")
            guard studio.space?.scope==scope else{return}
            switch state {
            case "queued","sending":testResult="Test queued. Lock your iPhone now. The service sends it in about 10 seconds."
            case "accepted":testResult="Apple accepted the test. If it didn’t appear, check Lock Screen, Focus and Scheduled Summary."
            case "retry":testResult="Delivery is delayed. The service will try again."
            case "on":testResult="Ready to send a test."
            default:testResult="Delivery failed. Reconnect notifications and retry."
            }
        }catch Issue.server(429){testResult="Wait 20 seconds between tests."}
        catch {testResult="Couldn’t reach this registration. Reconnect and try again."}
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
                Text("Alerts follow the workspace you open on this iPhone. Mac alerts require a connected desktop. Cloud jobs can notify you while the Mac is off.")
            }
            if alerts.enabled {
                Section {
                    Toggle("Reviews and approvals",isOn:$alerts.reviews)
                    Toggle("Failures",isOn:$alerts.failures)
                    Toggle("Finished jobs and workflows",isOn:$alerts.completions)
                    Toggle("Play sound",isOn:$alerts.sound)
                } header:{Text("Alert me about")} footer:{
                    Text("Alerts use short descriptions. Prompts, source files and tool arguments stay off the lock screen. Tap to open MAGS and review before deciding.")
                }
                .onChange(of:[alerts.reviews,alerts.failures,alerts.completions,alerts.sound]){_,_ in alerts.changed()}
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
    @Environment(\.dismiss) var dismiss
    var body:some View {
        NavigationStack {
            Group {
                if studio.space==nil {ProgressView("Loading workspace…")}
                else if route.scope != studio.space?.scope {
                    ContentUnavailableView("Different workspace",systemImage:"folder",description:Text("Switch to the workspace that received this alert to review it."))
                }else if route.kind=="test" { NotificationPreferences() }
                else if ["macFailed","macDone"].contains(route.kind) {WorkflowBoard()}
                else if ["failed","done"].contains(route.kind),let id=route.job {
                    if let job=studio.snapshot.jobs[id],job.belongs(to:route.scope){ Detail(id:id) }
                    else {ContentUnavailableView("Waiting for the job",systemImage:"arrow.triangle.2.circlepath",description:Text("Check your connection and refresh Studio if this result hasn’t synced."))}
                }else{ReviewCenter()}
            }
            .toolbar {ToolbarItem(placement:.cancellationAction){Button("Close"){dismiss()}}}
        }
        .task {
            guard route.scope==studio.space?.scope else{return}
            await studio.sync()
            await studio.pollDesktops()
            await studio.refreshReviewIndex()
        }
    }
}
