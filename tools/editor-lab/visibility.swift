// Observe only the two supplied fixture PIDs. Never collect titles, pixels or names.
// A window being on screen does not guarantee every part of it is visible.
import AppKit
import CoreGraphics
import Foundation
guard CommandLine.arguments.count == 3,
      let desktop = Int32(CommandLine.arguments[1]),
      let editor = Int32(CommandLine.arguments[2]) else { exit(2) }
let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                         kCGNullWindowID) as? [[String:Any]]
func state(_ pid: Int32) -> [String:Any] {
    var result: [String:Any] = [:]
    if let application = NSRunningApplication(processIdentifier:pid) {
        result["front"] = application.isActive
        result["hidden"] = application.isHidden
    }
    if let windows = windows {
        let matches = windows.filter { row in
            guard (row["kCGWindowOwnerPID"] as? NSNumber)?.int32Value == pid,
                  (row["kCGWindowLayer"] as? NSNumber)?.intValue == 0,
                  let b = row["kCGWindowBounds"] as? [String:Any],
                  let w = b["Width"] as? NSNumber, let h = b["Height"] as? NSNumber
            else { return false }
            return w.intValue >= 320 && h.intValue >= 240
        }
        result["onscreen"] = !matches.isEmpty
        result["windows"] = matches.count
    }
    return result
}
let status: [String:Any] = ["desktop":state(desktop), "editor":state(editor),
                             "display_asleep":CGDisplayIsAsleep(CGMainDisplayID()) != 0]
print(String(data: try JSONSerialization.data(withJSONObject:status), encoding:.utf8)!)
