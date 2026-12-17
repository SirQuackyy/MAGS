import Foundation

/// Captures exactly what was reviewed, before a sign-in refresh or network wait.
struct AgentRequest: Identifiable {
    let id: UUID
    let workspace: Workspace
    let profile: Profile
    let mac: DesktopDevice?
    let planning: Bool
    let prompt: String
    let summary: String
    let context: Entry?

    init(id: UUID, workspace: Workspace, profile: Profile, mac: DesktopDevice?,
         planning: Bool, text: String, context: Entry?) throws {
        self.id=id
        self.workspace=workspace
        self.profile=profile
        self.mac=mac
        self.context=context
        let trimmed=text.trimmingCharacters(in:.whitespacesAndNewlines)
        guard !trimmed.isEmpty, !trimmed.contains("\0"), !PreviousTask.decision(trimmed) else { throw Issue.invalid }
        let stripped = trimmed.replacingOccurrences(of:#"(?i)^feature\s*:\s*"#,with:"",options:.regularExpression)
        guard !stripped.isEmpty, !PreviousTask.decision(stripped) else {throw Issue.invalid}
        if stripped.contains(WorkflowDraftStep.marker) {
            guard stripped.hasPrefix(WorkflowDraftStep.prefix),mac?.stepContractVersion==1 else{throw Issue.stale}
        }
        self.summary=stripped
        self.planning = mac != nil || planning || trimmed != stripped
        var result = self.planning && mac == nil ? "feature: "+stripped : stripped
        if let context {
            guard context.blob != nil,workspace.manifest.files.contains(context),
                  !context.path.contains("\n"),!context.path.contains("\r") else { throw Issue.stale }
            let quoted=try JSONEncoder().encode(context.path)
            result += "\n\nProject file to inspect: "+String(decoding:quoted,as:UTF8.self)
        }
        guard result.utf8.count <= 8192 else {throw Issue.oversized}
        if let mac { guard mac.ready else {throw Issue.stale} }
        prompt=result
    }
    func check(_ current: Workspace?, profile active: Profile?, devices: [DesktopDevice]) throws {
        guard active==profile, current?.scope==workspace.scope, current?.head==workspace.head else { throw Issue.stale }
        if let mac {
            let strict=prompt.contains(WorkflowDraftStep.marker)
            guard devices.contains(where:{$0.id==mac.id && $0.session==mac.session && $0.ready && (!strict || $0.stepContractVersion==1)}) else {throw Issue.stale}
        }
    }
    func cloudDraft() throws -> Draft {
        guard mac==nil else {throw Issue.stale}
        return try ProjectTool(role:"studio",tool:"codex").draft(input:prompt,space:workspace,commit:profile.commit)
    }
}

// The desktop validates this same manifest before both drafting and approval.
// Each occurrence keeps its own UUID, inputs and explicit ordering decision.
struct WorkflowDraftStep:Identifiable {
    enum Intent:String,CaseIterable,Identifiable {
        case preferred="preferred-method",output="required-output",method="required-method",review="manual-review"
        var id:String {rawValue}
        var label:String {switch self{
            case .preferred:return "Preferred method"
            case .output:return "Required output"
            case .method:return "Required method"
            case .review:return "Manual review"
        }}
    }
    let id:UUID
    let panel:StudioPanel
    var notes=""
    var method:String
    var intent:Intent
    var afterPrevious=false
    init(panel:StudioPanel,tool:String?=nil,id:UUID=UUID()){
        self.id=id
        self.panel=panel
        method=tool ?? panel.tools.first ?? ""
        intent=panel.tools.isEmpty ? .review:.preferred
    }
    static let prefix="Studio workflow • "
    static let marker="\nMAGS step manifest v1 "
    static func brief(goal:String,steps:[Self])throws->String{
        let goal=goal.trimmingCharacters(in:.whitespacesAndNewlines)
        guard !goal.isEmpty,!PreviousTask.decision(goal),!goal.contains("\0"),
              !steps.isEmpty,Set(steps.map(\.id)).count==steps.count,steps.count<=128 else {throw Issue.invalid}
        var result=prefix+goal+"\n"
        var rows=[[String:Any]]()
        var list="\nRequested Studio modules:\n"
        for (i,s) in steps.enumerated(){
            guard !s.notes.contains("\0"),!PreviousTask.decision(s.notes),
                  s.method.isEmpty ? s.intent == .review:s.panel.tools.contains(s.method),
                  !s.afterPrevious || i>0 else{throw Issue.invalid}
            let id=s.id.uuidString.lowercased()
            let notes=s.notes.trimmingCharacters(in:.whitespacesAndNewlines)
            if !notes.isEmpty {result+="\nStep "+id+" · "+s.panel.title+" instructions: "+notes+"\n"}
            let label=s.intent == .review ? "user step: review the final candidate":s.method
            list+="\(i+1). "+s.panel.title+" — "+label+"\n"
            var row:[String:Any]=["id":id,"module":s.panel.id,"intent":s.intent.rawValue,
                                  "tools":s.method.isEmpty ? []:[s.method],"after":NSNull()]
            if s.afterPrevious {row["after"]=steps[i-1].id.uuidString.lowercased()}
            rows.append(row)
        }
        let data=try JSONSerialization.data(withJSONObject:rows,options:[.sortedKeys,.withoutEscapingSlashes])
        result+="\nMap each unique step id to one task in contract.steps. Run independent work together. Preserve direct after dependencies. For required-output, declare a typed output or asset with that id. For required-method, declare that tool in contract.methods on a permitted task. For preferred-method, an authorized alternative is acceptable. For manual-review include owner-review in checks. Never infer approval or payment."
        result+=list+marker+String(decoding:data,as:UTF8.self)
        guard result.utf8.count<=8192 else {throw Issue.oversized}
        return result
    }
}
