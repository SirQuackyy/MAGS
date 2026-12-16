import SwiftUI

struct SyncedSettings: View {
    @EnvironmentObject private var studio: Studio
    @Environment(\.scenePhase) private var scenePhase
    @State private var selected: String
    @State private var confirmation: Proposal?
    @State private var refreshed = false
    private struct Proposal:Identifiable {
        let id=UUID()
        let feed,key,title,detail:String
        let version:Int
    }
    init(initial:String="") { _selected=State(initialValue:initial) }
    private var feed:String { selected.isEmpty ? (studio.devices.first?.feed ?? PreferencePage.cloud) : selected }
    private var cloud:Bool { feed==PreferencePage.cloud }
    private var device:DesktopDevice? { studio.devices.first{$0.feed==feed} }
    private var name:String { cloud ? "Cloud" : device?.name ?? "Desktop · "+String(feed.prefix(4)).uppercased() }
    private var page:PreferencePage? {studio.preferences.pages[feed]}
    private var pending:Int {page?.fields.values.filter{$0.pending != nil}.count ?? 0}
    private var local:Int {studio.preferences.outbox.values.filter{$0.feed==feed}.count}
    private var problem:Bool {
        studio.preferences.conflicts.contains{$0.hasPrefix(feed+"/")} || page?.fields.values.contains{$0.issue != nil}==true
    }
    private var status:String {
        if local>0 {return studio.settingsDelayed ? "Saved on iPhone · Retrying" : "Saving \(local) change\(local==1 ? "" : "s")…"}
        if studio.settingsDelayed {return "Last known settings · Reconnecting"}
        if problem {return "Review changed settings"}
        if pending>0 {return device?.online==true ? "Applying on desktop…" : "Saved in cloud · Waiting for desktop"}
        if !refreshed {return "Checking for changes…"}
        if page?.fields.isEmpty != false {return "Waiting for settings"}
        if !cloud && device?.online != true {return "Offline · Last synced settings"}
        return cloud ? "Cloud settings saved" : "Synced with desktop"
    }
    var body:some View {
        List {
            Section {
                Menu {
                    Button {selected=PreferencePage.cloud} label:{Label("Cloud",systemImage:cloud ? "checkmark":"cloud")}
                    ForEach(studio.devices) { d in
                        Button {selected=d.feed} label:{Label(d.name+(d.online ? "" : " · Offline"),systemImage:d.feed==feed ? "checkmark":"desktopcomputer")}
                    }
                } label:{
                    HStack(spacing:12) {
                        Image(systemName:cloud ? "cloud.fill":"desktopcomputer").font(.title2).foregroundStyle(Color.linkBlue)
                        VStack(alignment:.leading,spacing:5) {
                            Text(name).font(.headline).foregroundStyle(.primary)
                            HStack(spacing:6){
                                if local>0 || (!refreshed && !studio.settingsDelayed) {ProgressView().controlSize(.mini)}
                                else {Circle().fill(problem || studio.settingsDelayed ? .orange : pending>0 || (!cloud && device?.online != true) ? Color.secondary : Color.signal).frame(width:7,height:7)}
                                Text(status).font(.caption).foregroundStyle(.secondary)
                            }
                        }
                        Spacer()
                        Image(systemName:"chevron.up.chevron.down").font(.footnote.bold()).foregroundStyle(Color.linkBlue)
                    }.padding(.vertical,4).contentShape(Rectangle())
                }.accessibilityLabel("Settings for "+name)
            } footer:{
                Text(cloud ? "Applies to cloud jobs in \(studio.workspaceName). Running jobs keep their current settings." :
                     "Applies to all projects on this computer. Changes sync automatically across paired devices. If the desktop is offline, it receives them when it reconnects.")
            }
            if let page,!page.fields.isEmpty {
                if cloud {
                    Section {
                        toggle("pauseQueue","Pause new cloud jobs")
                        number("parallelJobs","Concurrent jobs",zero:"Service default")
                    } header:{Text("Cloud queue")} footer:{
                        Text("Pausing keeps new work queued. The concurrency limit can reduce how many jobs start at once. Service and spending limits still apply.")
                    }
                    Section {
                        toggle("allowFilms","Allow new cloud videos")
                    } header:{Text("Devlogs")} footer:{Text("Turning this off prevents new cloud renders. Existing renders can finish.")}
                } else {
                    Section {
                        toggle("autoResolve","Auto-resolve conflicts","Let the agent back up local edits, test Unity drafts and accept verified task repairs. Existing reviews still need your decision.")
                        toggle("validateUnity","Check manual drafts in Unity")
                        toggle("autoMerge","Auto-merge into my project","With Autopilot on, merge the final result into your project when all required checks pass and the tree is clean.")
                        toggle("allowBatch","Allow Unity batch mode")
                    } header:{Text("Merges & QA")} footer:{
                        Text("Conflict resolution and final approval are separate. Automatic Unity repairs need batch mode, a matching Editor and passing tests.")
                    }
                    Section {
                        toggle("autopilot","Autopilot","Start eligible backlog work on this desktop. This may use provider credits.")
                        toggle("stopOnFailure","Stop after a failure")
                        toggle("quickEdit","Route small tasks to Quick Edit")
                        number("parallelFeatures","Parallel features")
                    } header:{Text("Autopilot")}
                    Section {
                        number("parallel","Parallel agents")
                        number("retries","Task retries")
                        toggle("notifications","Desktop notifications")
                    } header:{Text("Execution")} footer:{Text("Changes to parallel agents take effect when the project reopens. Your iPhone notification preferences stay separate.")}
                    Section {
                        toggle("autoApprove","Auto-approve blueprints","Allow eligible blueprints within your limits to proceed without a separate approval.")
                        number("scriptLimit","Script limit")
                        number("assetLimit","Asset limit")
                        toggle("autoAccept","Accept passing assets","Accept assets that passed the automated checks with no warnings.")
                        toggle("autoPresets","Apply import presets")
                        toggle("autoPR","Open PR after QA","Allow this computer to open a pull request after passing QA.")
                    } header:{Text("Approvals")}
                    Section {
                        toggle("onlineAssets","Online asset search")
                        toggle("defaultFolders","Include default folders")
                        number("downloadMB","Download limit",suffix:" MB")
                        toggle("updates","Check for updates on launch")
                    } header:{Text("Library & updates")} footer:{Text("Credentials, folders, command permissions and sign-ins stay on the computer.")}
                }
            } else if refreshed || studio.settingsDelayed {
                Section {
                    Text(studio.settingsDelayed ? "Couldn’t reach settings. Pull down to retry." : "Open MAGS 54 or later on this computer and connect this workspace to publish its settings.")
                    Button("Check again"){ Task {await refresh()} }
                }
            }
        }
        .navigationTitle("Settings").navigationBarTitleDisplayMode(.inline)
        .refreshable {await refresh()}
        .task(id:feed+"|"+(studio.space?.scope ?? "")+"|"+String(scenePhase == .active)){
            guard scenePhase == .active else{return}
            if selected.isEmpty {selected=feed}
            refreshed=false;confirmation=nil
            while !Task.isCancelled {
                await refresh()
                try? await Task.sleep(for:.seconds(pending>0 ? 2:5))
            }
        }
        .alert(item:$confirmation){ item in
            Alert(title:Text("Enable \(item.title)?"),message:Text(item.detail),primaryButton:.default(Text("Enable")){
                if item.feed==feed {studio.changeSetting(item.feed,item.key,1,version:item.version)}
            },secondaryButton:.cancel())
        }
    }
    private func refresh()async {
        let target=feed
        await studio.reloadSettings(target)
        if !Task.isCancelled && target==feed {refreshed=true}
    }
    private func value(_ key:String,_ row:PreferencePage.Field)->Int {
        studio.preferences.outbox[feed+"/"+key]?.value ?? row.pending ?? row.value
    }
    @ViewBuilder private func detail(_ key:String,_ row:PreferencePage.Field)->some View {
        let id=feed+"/"+key
        if studio.preferences.outbox[id] != nil { Text("Saving from iPhone…").font(.caption).foregroundStyle(.secondary) }
        else if row.pending != nil {Text(device?.online==true ? "Waiting for confirmation":"Queued for reconnect").font(.caption).foregroundStyle(Color.linkBlue)}
        else if row.issue != nil || studio.preferences.conflicts.contains(id) {
            Text(row.issue=="save" ? "Desktop couldn’t save. Check its settings and try again." : "Changed on another device. The current value is shown. Edit again to replace it.")
                .font(.caption).foregroundStyle(.orange)
        }
    }
    @ViewBuilder private func toggle(_ key:String,_ title:String,_ caution:String?=nil)->some View {
        if let row=page?.fields[key] {
            let target=feed
            VStack(alignment:.leading,spacing:3){
                Toggle(title,isOn:Binding(get:{value(key,row)==1},set:{on in
                    if on,let caution {confirmation=Proposal(feed:target,key:key,title:title,detail:caution,version:row.version)}
                    else {studio.changeSetting(target,key,on ? 1:0,version:row.version)}
                })).tint(Color.signal).disabled(locked(row))
                detail(key,row)
            }
        }
    }
    private func locked(_ row:PreferencePage.Field)->Bool {
        guard let sent=row.sent,row.pending != nil else{return false}
        return Date().timeIntervalSince1970-Double(sent)/1000<75
    }
    @ViewBuilder private func number(_ key:String,_ title:String,zero:String?=nil,suffix:String="")->some View {
        if let row=page?.fields[key],let range=PreferencePage.limits[key] {
            let n=value(key,row)
            let target=feed
            let step=key=="downloadMB" ? 16 : 1
            VStack(alignment:.leading,spacing:3) {
                Stepper(value:Binding(get:{n},set:{studio.changeSetting(target,key,$0,version:row.version)}),in:range,step:step) {
                    LabeledContent(title,value:n==0 ? zero ?? "0" : "\(n)"+suffix).monospacedDigit()
                }.disabled(locked(row))
                detail(key,row)
            }
        }
    }
}
