// The opaque private-key representation is bound to the Secure Enclave that
// created it. No SecItem, keychain item or user-presence policy is needed.
import Foundation
import CryptoKit
import Security
import LocalAuthentication

private enum VaultError: Error { case unavailable, malformed }
private struct Envelope: Codable {
    let version: Int
    let device: Data
    let peer: Data
    let payload: Data
}

private let contextID = Data("studio.mags.cloud.mac.session.v3/\(getuid())".utf8)
private func sessionKey(_ secret: SharedSecret, _ peer: Data) -> SymmetricKey {
    secret.hkdfDerivedSymmetricKey(using: SHA256.self, salt: contextID,
        sharedInfo: peer, outputByteCount: 32)
}

private func transformSession(_ input: Data, seal: Bool) throws -> Data {
    guard SecureEnclave.isAvailable else { throw VaultError.unavailable }
    let context = LAContext()
    context.interactionNotAllowed = true
    if seal {
        guard let access = SecAccessControlCreateWithFlags(nil,
            kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly, [.privateKeyUsage], nil)
            else { throw VaultError.unavailable }
        let device = try SecureEnclave.P256.KeyAgreement.PrivateKey(
            compactRepresentable: false, accessControl: access, authenticationContext: context)
        let ephemeral = P256.KeyAgreement.PrivateKey()
        let peer = ephemeral.publicKey.x963Representation
        let secret = try ephemeral.sharedSecretFromKeyAgreement(with: device.publicKey)
        let key = sessionKey(secret, peer)
        guard let payload = try AES.GCM.seal(input, using: key, authenticating: contextID).combined
            else { throw VaultError.malformed }
        return try JSONEncoder().encode(Envelope(version: 3, device: device.dataRepresentation,
            peer: peer, payload: payload))
    }
    let box = try JSONDecoder().decode(Envelope.self, from: input)
    guard box.version == 3, box.peer.count == 65 else { throw VaultError.malformed }
    let device = try SecureEnclave.P256.KeyAgreement.PrivateKey(
        dataRepresentation: box.device, authenticationContext: context)
    let peer = try P256.KeyAgreement.PublicKey(x963Representation: box.peer)
    let secret = try device.sharedSecretFromKeyAgreement(with: peer)
    return try AES.GCM.open(AES.GCM.SealedBox(combined: box.payload),
        using: sessionKey(secret, box.peer), authenticating: contextID)
}

// In-process only. No passwords or session material in shell arguments,
// environment, command output, or a freestanding decryption helper.
@_cdecl("mags_device_session")
public func deviceSession(_ seal: Int32, _ bytes: UnsafePointer<UInt8>, _ count: Int,
                          _ out: UnsafeMutablePointer<UInt8>, _ capacity: Int) -> Int {
    guard count > 0, count <= 262144, capacity > 0, seal == 0 || seal == 1 else { return -1 }
    do {
        let result = try transformSession(Data(bytes: bytes, count: count), seal: seal == 1)
        guard !result.isEmpty, result.count <= capacity else { return -1 }
        result.copyBytes(to: out, count: result.count)
        return result.count
    } catch { return -1 }
}
