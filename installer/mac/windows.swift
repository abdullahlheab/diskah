// Prints the process ids of all diskah windows on the screen.
import CoreGraphics

let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) ?? [] as CFArray
for window in windows as! [[String: Any]] {
  let name = window[kCGWindowOwnerName as String] as? String
  let bounds = window[kCGWindowBounds as String] as? [String: Double]
  if name == "diskah", let width = bounds?["Width"], width > 300 {
    print(window[kCGWindowOwnerPID as String]!)
  }
}
