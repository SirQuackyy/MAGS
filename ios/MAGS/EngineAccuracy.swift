import Foundation
import SwiftUI
import Charts

struct ComparisonReport: Decodable {
    let projectId, interval: String
    let retentionDays: Int
    let overall, series: [Group]
    let recent: [Sample]

    struct Group: Decodable, Identifiable {
        let period, tool, unity, engine, metric, profile, reference: String
        let attempts, inputs, unstable, scored, matched, different, unscoredAttempts: Int
        let agreement, fieldAgreement, coverage, missedFailureRate, diagnosticPrecision, diagnosticRecall: Double?
        let falsePass, falseFail, unityFailures, missing, extra: Int
        let reasons: [String:Int]
        var cohort: String { [tool, unity, engine, metric, profile, reference].joined(separator: "/") }
        var id: String { cohort + "/" + period }
        var calibration: Bool { reference == "cloud-unity-calibration" }
        var title: String {
            switch tool {
            case "unity_compile": return "C# compilation"
            case "unity_scene_graph": return "Scene hierarchy"
            case "unity_live_eval": return "Scene statistics"
            case "unity_run_tests": return "Unity tests"
            case "unity_prefab_wire": return "Prefab edits"
            default: return "Other operations"
            }
        }
    }
    struct Sample: Decodable, Identifiable {
        let tool, unity, engine, metric, profile, reference, job, revision, status: String
        let reason, fixture: String?
        let differences: [String]?
        let at: Int
        let standaloneMs, unityMs: Int?
        var cohort: String { [tool, unity, engine, metric, profile, reference].joined(separator: "/") }
        var id: String { cohort + "/" + job }
    }
}

extension AccountCloud {
    func accuracy(project: String, interval: String) async throws -> ComparisonReport {
        #if DEBUG && targetEnvironment(simulator)
        if SimulatorStudy.enabled {
            let response = SimulatorStudy.comparison(project,interval)
            return try JSONDecoder().decode(ComparisonReport.self,from:JSONSerialization.data(withJSONObject:response))
        }
        #endif
        guard let subject = owner, UUID(uuidString: project) != nil,
              workspace?.profile?.projectID == project else { throw Issue.account }
        let access = try await token()
        let reply = try await Self.request("/projects/\(project)/engine/comparisons",
                                           token: access, method: "POST", body: ["interval":interval])
        guard subject == owner, workspace?.profile?.projectID == project else { throw Issue.account }
        let report = try JSONDecoder().decode(ComparisonReport.self, from: JSONSerialization.data(withJSONObject: reply))
        guard report.projectId == project, report.interval == interval else { throw Issue.invalid }
        return report
    }
}

private func percent(_ value: Double?) -> String {
    value?.formatted(.percent.precision(.fractionLength(0...1))) ?? "No data"
}

struct EngineAccuracy: View {
    @EnvironmentObject private var account: AccountCloud
    @EnvironmentObject private var studio: Studio
    @State private var report: ComparisonReport?
    @State private var interval = "week"
    @State private var error: String?
    @State private var request = UUID()
    @State private var loading = false
    let project: String

    var body: some View {
        List {
            Section {
                Picker("Group results by", selection: $interval) {
                    Text("Day").tag("day")
                    Text("Week").tag("week")
                    Text("Month").tag("month")
                }.pickerStyle(.segmented)
            } footer: {
                Text("Standalone tools and cloud Unity inspect the same saved files. Comparisons measure agreement and never approve a merge.")
            }
            if let error {
                Section {
                    Label(error, systemImage: "exclamationmark.triangle")
                    Button("Try again") { Task { await load() } }
                }
            }
            if loading && report == nil { ProgressView("Loading comparisons…") }
            if let report, report.projectId == studio.profile?.projectID, report.interval == interval {
                if report.overall.isEmpty {
                    ContentUnavailableView("No comparisons yet", systemImage: "chart.xyaxis.line",
                        description: Text("When a cloud Unity job finishes, MAGS checks whether a standalone tool can repeat it. Your first results will appear here."))
                } else {
                    Section {
                        ForEach(report.overall) { group in
                            NavigationLink {
                                AccuracyDetails(group: group, report: report)
                            } label: {
                                VStack(alignment: .leading, spacing: 6) {
                                    HStack {
                                        Text(group.calibration ? "Compiler calibration" : group.title).font(.headline)
                                        Spacer()
                                        Text(percent(group.agreement)).monospacedDigit().bold()
                                    }
                                    if group.calibration {
                                        Text("Fixed examples · Excluded from project accuracy").font(.caption).foregroundStyle(.secondary)
                                    }
                                    Text("Unity \(group.unity) · \(group.engine)").font(.caption).foregroundStyle(.secondary)
                                    Text("\(group.matched) of \(group.scored) agreed · \(group.inputs) unique inputs").font(.subheadline)
                                    if group.falsePass > 0 {
                                        Label("\(group.falsePass) \(group.falsePass == 1 ? "failure" : "failures") missed", systemImage: "exclamationmark.triangle").foregroundStyle(Color.caution)
                                    } else if group.scored == 0 {
                                        Text("No comparable results").foregroundStyle(.secondary)
                                    }
                                }.padding(.vertical, 4)
                            }
                        }
                    } header: { Text("Agreement by tool") } footer: {
                        Text("Showing \(report.retentionDays) days. Repeated inputs count once per period. Conflicting repeats are excluded and shown separately.")
                    }
                }
            }
        }
        .navigationTitle("Unity comparisons")
        .navigationBarTitleDisplayMode(.inline)
        .task(id: interval) { await load() }
        .refreshable { await load() }
        .onChange(of: account.owner) { _,_ in request = UUID(); report = nil }
        .onChange(of: studio.profile?.projectID) { _,_ in request = UUID(); report = nil }
    }

    @MainActor private func load() async {
        let id = UUID()
        request = id
        loading = true
        error = nil
        defer { if id == request { loading = false } }
        do {
            let value = try await account.accuracy(project: project, interval: interval)
            if id == request && !Task.isCancelled { report = value }
        } catch {
            if id == request && !Task.isCancelled { self.error = "Couldn’t refresh comparisons. Check your connection and sign-in." }
        }
    }
}

private struct AccuracyDetails: View {
    let group: ComparisonReport.Group
    let report: ComparisonReport
    var body: some View {
        List {
            if group.calibration {
                Section {
                    Label("Fixed examples", systemImage: "testtube.2")
                    Text("These small programs run in an isolated project with known compiler outcomes. The results are separate from comparisons on your game.").font(.subheadline)
                }
            }
            Section {
                LabeledContent("Agreement", value: percent(group.agreement))
                LabeledContent("Exact matches", value: "\(group.matched) of \(group.scored)")
                LabeledContent("Coverage", value: "\(group.scored) of \(group.inputs) inputs")
                LabeledContent("Different results", value: String(group.different))
                LabeledContent("Conflicting repeats", value: String(group.unstable))
                LabeledContent("Total attempts", value: String(group.attempts))
            } footer: {
                Text("Coverage shows how many unique inputs could be compared. Agreement measures exact matches within that group.")
            }
            let points = report.series.filter { $0.cohort == group.cohort && $0.agreement != nil }
            if !points.isEmpty {
                Section("Agreement over time · UTC") {
                    Chart(points) { row in
                        PointMark(x: .value("Period", row.period), y: .value("Agreement", row.agreement ?? 0))
                            .accessibilityLabel(row.period)
                            .accessibilityValue(percent(row.agreement))
                    }
                    .chartYScale(domain: 0...1)
                    .chartYAxis { AxisMarks(values: [0.0,0.5,1.0]) { tick in
                        AxisGridLine()
                        AxisValueLabel { Text(percent(tick.as(Double.self))) }
                    } }
                    .frame(height: 150)
                    ForEach(points.reversed()) { row in
                        LabeledContent(row.period, value: "\(row.matched)/\(row.scored) · \(percent(row.agreement))")
                    }
                }
            }
            if group.tool == "unity_compile" {
                Section {
                    LabeledContent("Unity failed", value: String(group.unityFailures))
                    LabeledContent("Standalone missed", value: String(group.falsePass))
                    LabeledContent("Missed failure rate", value: percent(group.missedFailureRate))
                    LabeledContent("False alarms", value: String(group.falseFail))
                    LabeledContent("Diagnostic precision", value: percent(group.diagnosticPrecision))
                    LabeledContent("Diagnostic recall", value: percent(group.diagnosticRecall))
                } header: { Text("Compiler reliability") } footer: {
                    Text(group.unityFailures == 0 ? "No Unity failures were observed among comparable inputs. Failure detection is still unmeasured." : "A missed failure means standalone compilation passed while Unity failed. Diagnostics match by error code, file, line and column.")
                }
            } else if group.scored > 0 {
                Section("Compared properties") {
                    LabeledContent("Property agreement", value: percent(group.fieldAgreement))
                    LabeledContent("Missing", value: String(group.missing))
                    LabeledContent("Extra", value: String(group.extra))
                }
            }
            if !group.reasons.isEmpty {
                Section("Unscored attempts") {
                    ForEach(group.reasons.keys.sorted(), id: \.self) { reason in
                        LabeledContent(reason.replacingOccurrences(of: "-", with: " ").capitalized,
                                       value: String(group.reasons[reason] ?? 0))
                    }
                }
            }
            Section("Recent attempts") {
                ForEach(report.recent.filter { $0.cohort == group.cohort }) { sample in
                    DisclosureGroup {
                        if let fixture = sample.fixture { LabeledContent("Example", value: fixture.capitalized) }
                        Text("Input \(sample.revision)").font(.caption.monospaced()).textSelection(.enabled)
                        if let reason = sample.reason { Text(reason.replacingOccurrences(of: "-", with: " ").capitalized) }
                        if let ms = sample.standaloneMs { LabeledContent("Standalone", value: "\(ms) ms") }
                        if let ms = sample.unityMs { LabeledContent("Cloud Unity", value: "\(ms) ms") }
                        ForEach(sample.differences ?? [], id: \.self) { Text($0).font(.caption.monospaced()) }
                    } label: {
                        LabeledContent(sample.status.capitalized, value: Date(timeIntervalSince1970: Double(sample.at)).formatted(date:.abbreviated,time:.shortened))
                    }
                }
            }
            Section("Environment") {
                LabeledContent("Editor", value: group.unity)
                LabeledContent("Standalone", value: group.engine)
                LabeledContent("Comparison", value: group.metric)
                Text(group.profile).font(.caption.monospaced()).textSelection(.enabled)
            }
        }.navigationTitle(group.calibration ? "Compiler calibration" : group.title).navigationBarTitleDisplayMode(.inline)
    }
}
