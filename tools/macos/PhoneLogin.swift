// Build together with the shipping DeviceSession.swift. This enrollment helper
// can add an initial session, never read, replace or export an existing one.
import CryptoKit
import Darwin
import Foundation

private typealias Object = [String: Any]
private enum Failure: Error { case local, network, rejected, denied, expired, mismatch, save }
private let api = "https://5nwp0td4pi.execute-api.us-east-1.amazonaws.com"
private let desktop = "h93n6igd9hssnnhs6et4pgnae"
private let idp = "https://cognito-idp.us-east-1.amazonaws.com/"
private let config = FileManager.default.homeDirectoryForCurrentUser
    .appendingPathComponent("Library/Application Support/gamedev-studio")

private final class NoRedirect: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
                    completionHandler: @escaping (URLRequest?) -> Void) { completionHandler(nil) }
}

private func digest(_ value: String) -> String {
    Data(SHA256.hash(data: Data(value.utf8))).base64EncodedString()
        .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_")
        .replacingOccurrences(of: "=", with: "")
}
private func binding(_ path: URL) throws -> [String] {
    let file = config.appendingPathComponent("account-projects").appendingPathComponent(digest(path.path))
    let values = try String(contentsOf: file, encoding: .utf8).components(separatedBy: "/")
    guard values.count == 2, values.allSatisfy({UUID(uuidString: $0)?.uuidString.lowercased() == $0})
        else { throw Failure.local }
    return values
}
private func request(_ session: URLSession, _ address: String, body: Object? = nil,
                     operation: String? = nil, token: String? = nil) async throws -> Object {
    var req = URLRequest(url: URL(string: address)!, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 15)
    if let operation {
        req.setValue("AWSCognitoIdentityProviderService." + operation, forHTTPHeaderField: "X-Amz-Target")
    }
    if let token { req.setValue("Bearer " + token, forHTTPHeaderField: "Authorization") }
    if let body {
        req.httpMethod = "POST"
        req.setValue(operation == nil ? "application/json" : "application/x-amz-json-1.1", forHTTPHeaderField: "Content-Type")
        req.httpBody = try JSONSerialization.data(withJSONObject: body)
    }
    let (data, response) = try await session.data(for: req)
    guard let http = response as? HTTPURLResponse, http.url == req.url else { throw Failure.rejected }
    if http.statusCode == 429 || http.statusCode >= 500 { throw Failure.network }
    guard http.statusCode == 200, data.count < 2_000_000,
          let result = try JSONSerialization.jsonObject(with: data) as? Object else { throw Failure.rejected }
    return result
}
private func save(_ value: Data, root: URL, expected: [String]) throws {
    let guardFD = open(config.appendingPathComponent("account-refresh.lock").path, O_RDWR | O_NOFOLLOW | O_CLOEXEC)
    guard guardFD >= 0 else { throw Failure.local }
    defer { close(guardFD) }
    guard flock(guardFD, LOCK_EX) == 0, try binding(root) == expected else { throw Failure.local }
    var sealed = [UInt8](repeating: 0, count: 262144)
    let count = value.withUnsafeBytes {
        deviceSession(1, $0.bindMemory(to: UInt8.self).baseAddress!, value.count, &sealed, 262144)
    }
    guard count > 0 else { throw Failure.save }
    let folder = config.appendingPathComponent("device-session-v3")
    let dir = open(folder.path, O_DIRECTORY | O_NOFOLLOW | O_RDONLY | O_CLOEXEC)
    guard dir >= 0 else { throw Failure.local }
    defer { close(dir) }
    var meta = stat()
    guard fstat(dir, &meta) == 0, meta.st_uid == geteuid(), meta.st_mode & 0o077 == 0 else { throw Failure.local }
    let pending = "enroll-" + UUID().uuidString
    let fd = openat(dir, pending, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, 0o600)
    guard fd >= 0 else { throw Failure.save }
    defer { close(fd); unlinkat(dir, pending, 0) }
    guard sealed.withUnsafeBytes({ Darwin.write(fd, $0.baseAddress!, count) }) == count,
          fsync(fd) == 0, renameatx_np(dir, pending, dir, "account", UInt32(RENAME_EXCL)) == 0
        else { throw Failure.save }
    _ = fsync(dir)
}
private func enroll() async throws {
    guard CommandLine.arguments.count == 2, geteuid() != 0 else { throw Failure.local }
    let root = URL(fileURLWithPath: CommandLine.arguments[1]).resolvingSymlinksInPath().standardizedFileURL
    let expected = try binding(root)
    var existing = stat()
    guard lstat(config.appendingPathComponent("device-session-v3/account").path, &existing) != 0,
          errno == ENOENT else { throw Failure.local }
    let options = URLSessionConfiguration.ephemeral
    options.urlCache = nil
    options.httpCookieStorage = nil
    options.urlCredentialStorage = nil
    let session = URLSession(configuration: options, delegate: NoRedirect(), delegateQueue: nil)
    defer { session.invalidateAndCancel() }
    let deadline = ProcessInfo.processInfo.systemUptime + 830
    let start = try await request(session, idp, body: ["AuthFlow":"CUSTOM_AUTH","ClientId":desktop,
        "AuthParameters":["USERNAME":expected[0]]], operation:"InitiateAuth")
    guard start["ChallengeName"] as? String == "CUSTOM_CHALLENGE",
          let challenge = start["ChallengeParameters"] as? Object, let context = start["Session"] as? String,
          let code = challenge["code"] as? String, code.range(of:"^[A-Z2-9]{12}$",options:.regularExpression) != nil,
          let poll = challenge["poll"] as? String, let proof = challenge["proof"] as? String else { throw Failure.rejected }
    let name = String((ProcessInfo.processInfo.hostName.components(separatedBy:".").first ?? "Mac")
        .replacingOccurrences(of:"[^a-zA-Z0-9_-]", with:"-", options:.regularExpression).prefix(63))
    var announced = false
    while true {
        guard ProcessInfo.processInfo.systemUptime < deadline else { throw Failure.expired }
        var state: String?
        do {
            state = try await request(session, api+"/desktop-login/status",
                body:["poll":poll, "code":code, "name":name])["state"] as? String
        } catch is URLError { } catch Failure.network { }
        if state == "approved" { break }
        if state == "denied" { throw Failure.denied }
        if state == "pending" && !announced {
            print("Approve Mac sign-in • " + name + " • " + code)
            fflush(stdout)
            announced = true
        }
        try await Task.sleep(nanoseconds: 4_000_000_000)
    }
    let grant = try await request(session, idp, body: ["ClientId":desktop, "Session":context,
        "ChallengeName":"CUSTOM_CHALLENGE","ChallengeResponses":["USERNAME":expected[0],"ANSWER":proof]],
        operation:"RespondToAuthChallenge")
    guard let auth = grant["AuthenticationResult"] as? Object, let token = auth["AccessToken"] as? String,
          let refresh = auth["RefreshToken"] as? String, !refresh.isEmpty else { throw Failure.rejected }
    do {
        let me = try await request(session, api+"/me", token:token)
        guard me["accountId"] as? String == expected[0], let projects = me["projects"] as? [Object],
              projects.contains(where: { $0["projectId"] as? String == expected[1] && $0["status"] as? String == "READY" &&
                  (($0["repository"] as? Object)?["fullName"] as? String)?.hasSuffix("/mags-"+expected[1]) == true })
            else { throw Failure.mismatch }
        let project = try await request(session, api+"/projects/"+expected[1]+"/studio", token:token)
        guard project["projectId"] as? String == expected[1] else { throw Failure.mismatch }
        // Leave the lease empty so 71.2 must refresh and validate its own grant.
        try save(JSONSerialization.data(withJSONObject: ["native:"+refresh, NSNull()] as [Any]), root:root, expected:expected)
    } catch {
        _ = try? await request(session, idp, body:["ClientId":desktop,"Token":refresh], operation:"RevokeToken")
        throw error
    }
    print("Mac session saved. Run MAGS preflight to verify refresh.")
}

@main struct PhoneLogin {
    static func main() async {
        do { try await enroll() }
        catch let error as Failure { print("Enrollment stopped (\(error))."); exit(1) }
        catch { print("Enrollment unavailable. Check the project binding and network."); exit(1) }
    }
}
