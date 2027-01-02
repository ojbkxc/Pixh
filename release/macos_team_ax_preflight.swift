// Read-only feasibility probe for the same installed ordinary Pixh.app.
// No AX action, event injection, screen capture, setting/TCC mutation,
// WebDriver/debug IPC, network request, secret or user content output.
// A successful preflight is NOT native consent or team execution proof.
import AppKit
import ApplicationServices
import CoreGraphics
import Foundation
import Darwin

private func refuse(_ stage: Int32) -> Never {
    FileHandle.standardError.write(Data("PIXH_MAC_TEAM_AX_PREFLIGHT_REFUSED_\(stage)\n".utf8))
    exit(stage)
}
private func require(_ condition: @autoclosure () -> Bool, _ stage: Int32) {
    if !condition() { refuse(stage) }
}
private func attr(_ element: AXUIElement, _ key: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, key as CFString, &value) == .success else {
        return nil
    }
    return value
}
private func text(_ element: AXUIElement, _ key: String) -> String? {
    attr(element, key) as? String
}
private func flag(_ element: AXUIElement, _ key: String) -> Bool? {
    (attr(element, key) as? NSNumber)?.boolValue
}
private func owned(_ element: AXUIElement, _ pid: pid_t) -> Bool {
    var actual: pid_t = 0
    return AXUIElementGetPid(element, &actual) == .success && actual == pid
}
// Split the historical stage 24 refusal into fixed subconditions only.
// No foreign node attributes, raw AX error values or tree contents are emitted.
private func children(_ element: AXUIElement, _ pid: pid_t, _ deadline: TimeInterval) -> [AXUIElement] {
    var value: CFTypeRef?
    let status = AXUIElementCopyAttributeValue(element, kAXChildrenAttribute as CFString, &value)
    if status == .success {
        guard let next = value as? [AXUIElement] else { refuse(49) }
        return next
    }
    // Missing children require a positive leaf proof: either the supported
    // attribute inventory confirms absence, or a supported AXChildren with
    // noValue has independently confirmed array count zero. Permission,
    // unsupported contradictions, timeout and malformed data never prove it.
    if status == .attributeUnsupported || status == .noValue {
        var names: CFArray?
        require(AXUIElementCopyAttributeNames(element, &names) == .success, 50)
        guard let names = names as? [String] else { refuse(51) }
        if !names.contains(kAXChildrenAttribute) { return [] }
        // Apple documents GetAttributeValueCount as the size of an AX array.
        // Do not equate noValue or a failed count query with an empty array.
        require(status == .noValue, 57)
        require(ProcessInfo.processInfo.systemUptime < deadline, 44)
        require(owned(element, pid), 60)
        var count: CFIndex = -1
        require(AXUIElementGetAttributeValueCount(element, kAXChildrenAttribute as CFString,
                                                 &count) == .success, 58)
        require(count == 0, 59)
        require(owned(element, pid), 60)
        require(ProcessInfo.processInfo.systemUptime < deadline, 44)
        return []
    }
    if status == .cannotComplete { refuse(53) }
    if status == .invalidUIElement { refuse(54) }
    refuse(55)
}
private func tree(_ root: AXUIElement, _ pid: pid_t) -> [AXUIElement] {
    var stack: [(AXUIElement, Int)] = [(root, 0)]
    var result: [AXUIElement] = []
    let deadline = ProcessInfo.processInfo.systemUptime + 10
    while let (node, depth) = stack.popLast() {
        require(ProcessInfo.processInfo.systemUptime < deadline, 44)
        require(depth <= 24, 45)
        require(result.count < 512, 46)
        var actual: pid_t = 0
        require(AXUIElementGetPid(node, &actual) == .success, 47)
        require(actual == pid, 48)
        // A remote WebKit accessibility node of unproven owner refuses.
        // No global system tree or other process is inspected.
        let next = children(node, pid, deadline)
        require(next.count <= 256, 56)
        result.append(node)
        for child in next.reversed() { stack.append((child, depth + 1)) }
    }
    return result
}
private func label(_ element: AXUIElement, _ expected: String) -> Bool {
    text(element, kAXTitleAttribute) == expected ||
        text(element, kAXDescriptionAttribute) == expected
}
private func uniquelyExposedButton(_ nodes: [AXUIElement], _ name: String) -> Bool {
    let hits = nodes.filter {
        text($0, kAXRoleAttribute) == kAXButtonRole && label($0, name)
    }
    guard hits.count == 1, let node = hits.first, flag(node, kAXEnabledAttribute) == true
    else { return false }
    var actions: CFArray?
    guard AXUIElementCopyActionNames(node, &actions) == .success,
          let names = actions as? [String]
    else { return false }
    // Observe the action's existence. Never perform it.
    return names.contains(kAXPressAction)
}
// Read-only prerequisite diagnostics. Codes 31..43 identify only the
// last observed failing subcondition during the bounded startup wait.
// Never emit a PID, path, title, bounds, timestamp or foreign window data.
private func visibleStage(_ pid: pid_t) -> Int32 {
    guard let windows = CGWindowListCopyWindowInfo(
        [.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID
    ) as? [[String: Any]] else { return 38 }
    let matches = windows.filter {
        guard ($0[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == pid,
              ($0[kCGWindowLayer as String] as? NSNumber)?.intValue == 0,
              let bounds = $0[kCGWindowBounds as String] as? [String: Any]
        else { return false }
        return ((bounds["Width"] as? NSNumber)?.doubleValue ?? 0) >= 320 &&
            ((bounds["Height"] as? NSNumber)?.doubleValue ?? 0) >= 480
    }
    if matches.isEmpty { return 39 }
    if matches.count != 1 { return 40 }
    return 0
}
// NSRunningApplication.launchDate is unavailable for processes launched
// directly (not via LaunchServices). Bind this Popen child to the kernel
// process birth, parent and uid using the SDK's proc_bsdinfo declaration.
private func kernelBirth(_ pid: pid_t, _ owner: pid_t,
                         _ lower: UInt64, _ upper: UInt64) -> (Int32, UInt64?) {
    var info = proc_bsdinfo()
    let size = Int32(MemoryLayout<proc_bsdinfo>.size)
    guard proc_pidinfo(pid, Int32(PROC_PIDTBSDINFO), 0, &info, size) == size,
          info.pbi_pid == UInt32(pid), info.pbi_ppid == UInt32(owner),
          info.pbi_uid == geteuid(), info.pbi_ruid == getuid()
    else { return (41, nil) }
    guard info.pbi_start_tvsec > 0, info.pbi_start_tvusec < 1_000_000
    else { return (42, nil) }
    let (seconds, overflow) = info.pbi_start_tvsec.multipliedReportingOverflow(by: 1_000_000)
    let (birth, overflow2) = seconds.addingReportingOverflow(info.pbi_start_tvusec)
    guard !overflow, !overflow2, lower <= birth, birth <= upper
    else { return (42, nil) }
    return (0, birth)
}
private func ownerWindowStage(_ pid: pid_t, _ executable: URL, _ owner: pid_t,
                              _ lower: UInt64, _ upper: UInt64,
                              _ retained: inout UInt64?) -> Int32 {
    let (stage, birth) = kernelBirth(pid, owner, lower, upper)
    if stage != 0 { return stage }
    guard let birth = birth else { return 41 }
    if let previous = retained, previous != birth { return 43 }
    retained = birth
    guard let app = NSRunningApplication(processIdentifier: pid) else { return 31 }
    guard !app.isTerminated else { return 32 }
    guard app.bundleIdentifier == "com.ojbkxc.pixh" else { return 33 }
    guard let appURL = app.bundleURL?.standardizedFileURL,
          appURL.path == executable.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().path
    else { return 34 }
    guard let nativeURL = app.executableURL?.standardizedFileURL, nativeURL.path == executable.path
    else { return 35 }
    guard app.isActive else { return 37 }
    return visibleStage(pid)
}

private func main() {
    let env = ProcessInfo.processInfo.environment
    require(env["PIXH_MAC_TEAM_AX_PREFLIGHT_INTENT"] == "verify-installed-team-ax-readonly-v1"
            && env["GITHUB_ACTIONS"] == "true" && env["RUNNER_OS"] == "macOS"
            && env["RUNNER_ENVIRONMENT"] == "github-hosted", 10)
    #if arch(arm64)
    require(env["RUNNER_ARCH"] == "ARM64", 11)
    #elseif arch(x86_64)
    require(env["RUNNER_ARCH"] == "X64", 11)
    #else
    refuse(11)
    #endif
    // Trusted installer owner provides the PID of its newly launched exact
    // app and actual Popen interval; no standalone application discovery.
    let nowSeconds = Date().timeIntervalSince1970
    guard nowSeconds.isFinite, nowSeconds > 0, nowSeconds < 10_000_000_000
    else { refuse(12) }
    let now = UInt64(nowSeconds * 1_000_000)
    guard CommandLine.arguments.count == 6,
          let pid = Int32(CommandLine.arguments[1]), pid > 1,
          let owner = Int32(CommandLine.arguments[3]), owner > 1, owner == getppid(),
          getuid() != 0, getuid() == geteuid(),
          let lower = UInt64(CommandLine.arguments[4]), lower > 0,
          let upper = UInt64(CommandLine.arguments[5]),
          lower <= upper, upper <= now, now - lower < 90_000_000
    else { refuse(12) }
    let executable = URL(fileURLWithPath: CommandLine.arguments[2]).standardizedFileURL
    require(executable.path == CommandLine.arguments[2] &&
            executable.resolvingSymlinksInPath().path == executable.path &&
            executable.lastPathComponent == "pixh" &&
            executable.deletingLastPathComponent().lastPathComponent == "MacOS" &&
            executable.deletingLastPathComponent().deletingLastPathComponent().lastPathComponent == "Contents" &&
            executable.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().lastPathComponent == "Pixh.app",
            13)
    // AXIsProcessTrusted has no permission-prompt option. This preflight
    // only checks current OS trust; never prompts or grants it.
    require(AXIsProcessTrusted(), 20)
    let deadline = ProcessInfo.processInfo.systemUptime + 25
    var lastStage: Int32 = 31
    var retainedBirth: UInt64?
    repeat {
        lastStage = ownerWindowStage(pid, executable, owner, lower, upper, &retainedBirth)
        if lastStage == 0 { break }
        if lastStage == 42 || lastStage == 43 { refuse(lastStage) }
        Thread.sleep(forTimeInterval: 0.2)
    } while ProcessInfo.processInfo.systemUptime < deadline
    require(lastStage == 0, lastStage)
    let app = AXUIElementCreateApplication(pid)
    require(owned(app, pid) && AXUIElementSetMessagingTimeout(app, 1.5) == .success, 22)
    guard let windows = attr(app, kAXWindowsAttribute) as? [AXUIElement],
          windows.count == 1, let main = windows.first, owned(main, pid),
          text(main, kAXRoleAttribute) == kAXWindowRole,
          text(main, kAXTitleAttribute) == "Pixh",
          flag(main, kAXMinimizedAttribute) == false
    else { refuse(23) }
    let nodes = tree(main, pid)
    require(nodes.filter { text($0, kAXRoleAttribute) == "AXWebArea" }.count == 1, 25)
    require(!nodes.contains { text($0, kAXRoleAttribute) == kAXSheetRole }, 26)
    require(uniquelyExposedButton(nodes, "团队任务"), 27)
    require(uniquelyExposedButton(nodes, "设置"), 28)
    let finalStage = ownerWindowStage(pid, executable, owner, lower, upper, &retainedBirth)
    require(finalStage == 0 && retainedBirth != nil, finalStage == 0 ? 29 : finalStage)
    // Fixed metadata only. Never claim actual consent, readback or isolation.
    print("{\"schema\":\"pixh-macos-team-ax-preflight-v1\",\"axTrusted\":true,\"exactOwnerWindow\":true,\"webAreaAndControlsExposed\":true,\"nativeConsentVerified\":false,\"controlledExecutionVerified\":false,\"externalNetworkIsolationVerified\":false}")
}
main()
