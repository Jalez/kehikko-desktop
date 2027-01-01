// Does this Mac have a Metal device, and which? The first question for C3: a shared texture needs a GPU.
import Metal
import Foundation
let all = MTLCopyAllDevices()
print("metal devices: \(all.count)")
for d in all { print("- \(d.name) lowPower=\(d.isLowPower) headless=\(d.isHeadless) unified=\(d.hasUnifiedMemory) maxThreadgroup=\(d.maxThreadsPerThreadgroup.width)") }
if let d = MTLCreateSystemDefaultDevice() { print("default: \(d.name)") } else { print("default: none") }
