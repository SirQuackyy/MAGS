import Foundation

/// The journal URL is already scoped to the signed-in subject and project.
/// Save the ticket before the first write. No prompts or access tokens in defaults.
struct RequestRecord: Codable, Identifiable, Equatable {
    let id, scope, feed, title, fingerprint: String
    let created: Date
    var state: String?
    var uncertain:Bool { state == nil || state == "queued" }
    var ticket:DesktopDevice.Receipt? {
        guard let state else { return nil }
        return DesktopDevice.Receipt(id:id,op:"start",state:state)
    }
    init(_ request:AgentRequest,mac:DesktopDevice) {
        id=request.id.uuidString.lowercased()
        scope=request.workspace.scope
        feed=mac.feed
        title=String(request.prompt.prefix(90)).components(separatedBy:.newlines).first ?? "Planning request"
        fingerprint=Data(request.prompt.utf8).digest
        created=Date()
    }
    mutating func reconcile(_ receipts:[DesktopDevice.Receipt]) {
        guard uncertain,let receipt=receipts.first(where:{$0.id==id && $0.op=="start" && $0.valid}) else{return}
        state=receipt.state
    }
}

struct DeliveryLedger {
    let file:URL
    init(_ journal:Journal) {file=journal.file.appendingPathExtension("requests")}
    func read() throws -> [RequestRecord] {
        guard FileManager.default.fileExists(atPath:file.path) else {return []}
        return try JSONDecoder().decode([RequestRecord].self,from:Data(contentsOf:file))
    }
    func save(_ items:[RequestRecord]) throws {
        let bytes=try JSONEncoder().encode(items)
        #if os(iOS)
        try bytes.write(to:file,options:[.atomic,.completeFileProtection])
        #else
        try bytes.write(to:file,options:.atomic)
        #endif
    }
}
