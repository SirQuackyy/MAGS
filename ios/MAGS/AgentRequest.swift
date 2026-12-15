import Foundation

/// Captures exactly what was reviewed, before a sign-in refresh or network wait.
struct AgentRequest: Identifiable {
    let id: UUID
    let workspace: Workspace
    let profile: Profile
    let mac: DesktopDevice?
    let planning: Bool
    let prompt: String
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
            guard devices.contains(where:{$0.id==mac.id && $0.session==mac.session && $0.ready}) else {throw Issue.stale}
        }
    }
    func cloudDraft() throws -> Draft {
        guard mac==nil else {throw Issue.stale}
        return try ProjectTool(role:"studio",tool:"codex").draft(input:prompt,space:workspace,commit:profile.commit)
    }
}
