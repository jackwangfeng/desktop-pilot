import AppKit
import ApplicationServices
import ScreenCaptureKit
import AVFoundation
import IOKit.pwr_mgt

@MainActor final class ShareWindow: NSWindow {
  override func cancelOperation(_ sender: Any?) {
    if let parent = sheetParent { parent.endSheet(self) }
    else { super.cancelOperation(sender) }
  }

  override func performClose(_ sender: Any?) {
    if let parent = sheetParent { parent.endSheet(self) }
    else { super.performClose(sender) }
  }
}

@MainActor final class App: NSObject, NSApplicationDelegate, NSWindowDelegate {
  let demo = Demo()
  let desktop = NSButton(checkboxWithTitle: "共享所有可见窗口（含新窗口）", target: nil, action: nil)
  private let ai = NSButton(checkboxWithTitle: "创建 AI 专用邀请（15 分钟）", target: nil, action: nil)
  private var aiDesktop = false
  fileprivate var aiMode: Bool { !entireDesktop && direct.state == .on && ai.state == .on }
  private var aiWatch: Timer?
  private var monitors: [DesktopTarget.Display] = []
  private var selectedMonitor: DesktopTarget.Display? {
    let index = picker.indexOfSelectedItem - 1
    return monitors.indices.contains(index) ? monitors[index] : nil
  }
  private var entireDesktop: Bool { selectedMonitor != nil }
  private var stopItem: NSStatusItem?
  private var localKey: Any?
  private var globalKey: Any?
  var second: NSWindow?
  let picker = NSPopUpButton()
  let banner = NSTextField(labelWithString: "")
  let status = NSTextField(labelWithString: "")
  let path = NSTextField(labelWithString: "")
  let allow = NSButton(checkboxWithTitle: "允许操作", target: nil, action: nil)
  let direct = NSButton(checkboxWithTitle: "局域网直连", target: nil, action: nil)
  let addresses = NSPopUpButton()
  let invitation = NSTextField(labelWithString: "")
  let webButton = NSButton(title: "复制浏览器链接", target: nil, action: nil)
  let fingerprint = NSTextField(labelWithString: "")
  let copyButton = NSButton(title: "复制邀请", target: nil, action: nil)
  private let sound = NSButton(checkboxWithTitle: "共享系统声音（不含麦克风）", target: nil, action: nil)
  private var audioCapture: SystemCapture?
  fileprivate var listener: UnsafeMutableRawPointer?
  private var clipboardVersion: Int?
  private let copyOut = NSButton(checkboxWithTitle: "自动发送新复制的文本到控制端", target: nil, action: nil)
  private let clipboard = NSButton(checkboxWithTitle: "允许手动读写文本剪贴板", target: nil, action: nil)
  private static var clipboardGeneration: UInt64 = 0
  private static weak var inputOwner: App?

  static func submitInput(_ generation: UInt64, _ width: UInt32, _ height: UInt32,
                          _ events: [Object]?) -> Bool {
    guard let host = inputOwner, let session = host.active else { return false }
    if host.resident { host.refreshConsole() }
    if host.screenLocked && events?.contains(where: { $0["kind"] as? String == "pasteText" }) == true { return false }
    let enabled = host.allow.state == .on && host.permitsView(true) &&
      (!host.screenLocked || (host.resident && host.allowLock))
    return session.directInput(generation, Int(width), Int(height), enabled ? events : nil)
  }

  private static weak var clipboardOwner: App?
  private var demoExport = false
  let start = NSButton(title: "开始共享", target: nil, action: nil)
  let refresh = NSButton(title: "刷新窗口", target: nil, action: nil)
  private let dismiss = NSButton(title: "关闭", target: nil, action: nil)
  let panel = ShareWindow(
    contentRect: NSRect(x: 0, y: 0, width: 668, height: 646),
    styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
  private var chatWindows: Task<Void, Never>?
  var active: LiveSession?
  var server: LocalSocket?
  var directory: String?
  var targets: [(pid_t, CGWindowID, String)] = []

  func applicationDidFinishLaunching(_ note: Notification) {
    panel.title = "DesktopPilot · 共享本机"
    panel.isReleasedWhenClosed = false
    panel.delegate = self
    #if EMBEDDED
    panel.styleMask = [.titled]
    panel.isRestorable = false
    #else
    panel.center()
    #endif
    let root = panel.contentView!
    func place(_ v: NSView, _ x: Int, _ y: Int, _ w: Int, _ h: Int) {
      v.frame = NSRect(x: x, y: y, width: w, height: h)
      root.addSubview(v)
    }
    let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""
    let title = NSTextField(labelWithString: "DesktopPilot · 共享本机    \(version)")
    title.font = .systemFont(ofSize: 22, weight: .semibold)
    #if EMBEDDED
    title.stringValue = "共享本机"
    place(title, 24, 585, 134, 36)
    dismiss.target = panel
    dismiss.action = #selector(NSWindow.performClose(_:))
    dismiss.keyEquivalent = "\u{1b}"
    place(dismiss, 510, 585, 138, 36)
    let offset = 138
    #else
    place(title, 24, 585, 340, 36)
    let offset = 0
    #endif
    let recording = NSButton(title: "屏幕录制", target: self, action: #selector(requestRecording))
    let accessibility = NSButton(title: "辅助功能", target: self, action: #selector(requestControl))
    let locate = NSButton(title: "定位应用", target: self, action: #selector(revealApplication))
    locate.toolTip = Bundle.main.bundlePath
    place(recording, 366 - offset, 585, 94, 36)
    place(accessibility, 460 - offset, 585, 94, 36)
    place(locate, 554 - offset, 585, 94, 36)
    banner.font = .systemFont(ofSize: 12)
    banner.textColor = .secondaryLabelColor
    place(banner, 24, 551, 620, 28)
    place(picker, 20, 506, 314, 36)
    place(refresh, 334, 506, 99, 36)
    place(allow, 444, 506, 96, 36)
    place(start, 541, 506, 107, 36)
    start.target = self
    start.action = #selector(toggle)
    refresh.target = self
    refresh.action = #selector(reload)
    picker.target = self
    picker.action = #selector(selection)
    place(desktop, 24, 471, 265, 30)
    place(ai, 24, 471, 265, 30)
    ai.target = self
    ai.action = #selector(aiChanged)
    place(sound, 24, 471, 265, 30)
    place(status, 292, 471, 355, 30)
    status.lineBreakMode = .byTruncatingTail
    status.font = .systemFont(ofSize: 14, weight: .medium)
    path.isSelectable = true
    path.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
    place(direct, 24, 439, 116, 28)
    place(addresses, 142, 438, 155, 30)
    place(invitation, 301, 440, 97, 23)
    place(webButton, 399, 438, 141, 30)
    webButton.isEnabled = false
    webButton.target = self
    webButton.action = #selector(copyBrowser)
    fingerprint.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
    fingerprint.isSelectable = true
    place(fingerprint, 24, 5, 620, 20)
    invitation.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
    invitation.lineBreakMode = .byTruncatingTail
    place(copyButton, 541, 438, 107, 30)
    copyButton.target = self
    copyButton.action = #selector(copyInvite)
    direct.target = self
    direct.action = #selector(directChanged)
    place(path, 24, 403, 620, 26)
    place(demo.view, 24, 32, 620, 360)
    place(clipboard, 24, 366, 260, 30)
    place(copyOut, 292, 366, 352, 30)
    allow.target = self
    allow.action = #selector(controlChanged)
    #if !EMBEDDED
    let menu = NSMenu()
    let item = menu.addItem(withTitle: "DesktopPilot", action: nil, keyEquivalent: "")
    let appMenu = NSMenu()
    appMenu.addItem(
      withTitle: "退出 DesktopPilot", action: #selector(NSApplication.terminate(_:)),
      keyEquivalent: "q")
    item.submenu = appMenu
    NSApp.mainMenu = menu
    #endif
    reload()
    #if !EMBEDDED
    panel.orderFrontRegardless()
    if CommandLine.arguments.contains("--demo-session") {
      try? banner.stringValue.write(
        toFile: NSHomeDirectory() + "/Library/Caches/DesktopPilot-Rust-demo.status", atomically: true,
        encoding: .utf8)
      allow.state = .on
      if let ip = ProcessInfo.processInfo.environment["PILOT_TEST_DIRECT"],
        picker.indexOfSelectedItem == 0, addresses.itemTitles.contains(ip)
      {
        addresses.selectItem(withTitle: ip)
        direct.state = .on
        directChanged()
        if ProcessInfo.processInfo.environment["PILOT_TEST_CONTROL"] == "1" { allow.state = .on }
        demoExport = true
      }
      toggle()
      demoExport = false
    } else {
      panel.makeKeyAndOrderFront(nil)
      NSApp.activate(ignoringOtherApps: true)
    }
    #endif
  }

  private func loadAddresses() {
    addresses.removeAllItems()
    guard let ptr = dp_direct_addresses() else { return }
    defer { dp_release(ptr) }
    let data = Data(bytes: ptr, count: strlen(ptr))
    if let ips = try? JSONDecoder().decode([String].self, from: data) {
      addresses.addItems(withTitles: ips)
    }
  }

  @objc private func controlChanged() {
    clipboard.isHidden = !entireDesktop
    clipboard.isEnabled = active == nil && entireDesktop && allow.state == .on && direct.state == .on
    copyOut.isHidden = clipboard.isHidden
    copyOut.isEnabled = clipboard.isEnabled
    if !clipboard.isEnabled { clipboard.state = .off; copyOut.state = .off }
  }

  @objc private func aiChanged() {
    allow.state = .off
    allow.title = aiMode ? "AI 可操作" : "允许控制"
    path.stringValue = aiMode ? "AI 可查看画面、控件名称、类型、位置和状态。勾选操作后可填表和点击。" :
      "勾选允许控制后，持有邀请的人可点击、输入并执行应用内操作。仅限可信设备。"
  }

  @objc func directChanged() {
    let local = direct.state != .on
    if !local { desktop.state = .off }
    ai.state = .off
    ai.isHidden = entireDesktop || local
    ai.isEnabled = active == nil
    desktop.isHidden = entireDesktop || !local
    allow.state = .off
    controlChanged()
    allow.title = local ? "允许操作" : "允许控制"
    allow.isEnabled = active == nil
    path.stringValue = local ? "仅共享选定窗口。" : "勾选允许控制后，持有邀请的人可点击、输入并执行应用内操作。仅限可信设备。"
    if entireDesktop {
      path.stringValue = "共享所选显示器的全部内容。允许控制后，键盘跟随系统焦点，可能作用于其他屏幕。"
    }
    desktop.isEnabled = active == nil && local && picker.indexOfSelectedItem > monitors.count
    addresses.isEnabled = active == nil && !local
    invitation.stringValue = addresses.numberOfItems == 0 ? "没有可用局域网地址" :
      (direct.state == .on ? "开始后生成邀请" : "")
  }

  private func invite() -> String? {
    guard let listener, let ptr = dp_direct_uri(listener) else { return nil }
    defer { dp_release(ptr) }
    return String(validatingUTF8: ptr)
  }

  @objc func copyInvite() {
    guard let link = invite() else { return }
    copyLink(link, button: copyButton)
  }

  @objc func copyBrowser() {
    guard !aiMode, let link = invite(), let url = URLComponents(string: link),
      let host = url.host, let port = url.port, let parts = url.fragment?.split(separator: "."),
      parts.count == 2 else { return }
    copyLink("https://\(host):\(port)/#web=\(parts[1])", button: webButton)
  }

  private func copyLink(_ link: String, button: NSButton) {
    let board = NSPasteboard.general
    board.clearContents()
    if board.setString(link, forType: .string) {
      clipboardVersion = board.changeCount
      copyButton.title = aiMode ? "复制 AI 邀请" : "复制邀请"
      webButton.title = "复制浏览器链接"
      button.title = "已复制"
    }
  }

  private func startDirect(_ socket: String, exportTo file: String?) throws {
    guard let ip = addresses.titleOfSelectedItem,
      let handle = socket.withCString({ endpoint in
        ip.withCString { address in
          if aiMode {
            let write: Int32 = allow.state == .on ? 1 : 0
            return aiDesktop ? dp_direct_start_ai_desktop(endpoint, address, write)
              : dp_direct_start_ai(endpoint, address, write)
          }
          return dp_direct_start_configured(endpoint, address)
        }
      }) else { throw PilotError.stopped }
    listener = handle
    if aiMode {
      guard invite()?.hasPrefix("pilot+ai://") == true else { throw PilotError.stopped }
      invitation.stringValue = allow.state == .on ? "AI 可操作" : "AI 只读"
      copyButton.title = "复制 AI 邀请"
      copyButton.isEnabled = true
      webButton.isHidden = true
      aiWatch = Timer.scheduledTimer(timeInterval: 0.5, target: self, selector: #selector(checkAI), userInfo: nil, repeats: true)
      return
    }
    guard let link = invite(), link.hasPrefix("pilot+tls://") else { throw PilotError.stopped }
    // Never put an invitation credential into a visible or accessible label.
    invitation.stringValue = allow.state == .on ? "可控制 · 保密" : "只读 · 保密"
    if let pin = URLComponents(string: link)?.fragment?.split(separator: ".").first {
      fingerprint.stringValue = "浏览器证书 SHA-256  " + pin.uppercased()
    }
    webButton.isEnabled = true
    copyButton.isEnabled = true
    if let file {
      let descriptor = Darwin.open(file, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, 0o600)
      guard descriptor >= 0 else { throw PilotError.stopped }
      let sink = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
      try sink.write(contentsOf: Data((link + "\n").utf8))
      try sink.close()
    }
  }

  @objc private func checkAI() {
    guard aiMode, let listener, dp_direct_active(listener) == 0 else { return }
    stop()
    selection()
    status.stringValue = "AI 共享已结束，邀请已失效"
  }

  @objc func selection() {
    desktop.isHidden = entireDesktop
    sound.isHidden = !entireDesktop
    sound.state = .off
    sound.isEnabled = entireDesktop
    direct.state = entireDesktop ? .on : .off
    direct.isEnabled = !entireDesktop && addresses.numberOfItems > 0
    copyButton.isEnabled = false
    directChanged()
    allow.state = .off
    desktop.state = .off
    desktop.isEnabled = picker.indexOfSelectedItem > monitors.count
    demo.view.isHidden = picker.indexOfSelectedItem != 0
    status.stringValue = "未共享 · 默认只读"
    start.isEnabled = !entireDesktop || addresses.numberOfItems > 0
    if !entireDesktop { path.stringValue = "仅共享选定窗口。允许操作后，客户端可修改文本并点击按钮。" }
  }

  @objc private func revealApplication() {
    NSWorkspace.shared.activateFileViewerSelecting([Bundle.main.bundleURL])
  }

  @objc private func requestRecording() {
    if !CGPreflightScreenCaptureAccess(), !CGRequestScreenCaptureAccess() {
      openPrivacyPane("Privacy_ScreenCapture")
    }
    updatePermissionBanner()
  }

  @objc private func requestControl() {
    if !AXIsProcessTrusted() {
      _ = AXIsProcessTrustedWithOptions(["AXTrustedCheckOptionPrompt": true] as CFDictionary)
      if !AXIsProcessTrusted() { openPrivacyPane("Privacy_Accessibility") }
    }
    updatePermissionBanner()
  }

  private func openPrivacyPane(_ pane: String) {
    if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?"+pane) {
      NSWorkspace.shared.open(url)
    }
  }

  func windowDidBecomeKey(_ notification: Notification) {
    updatePermissionBanner()
  }

  private func updatePermissionBanner() {
    let ax = AXIsProcessTrusted()
    let screen = CGPreflightScreenCaptureAccess()
    let hint = screen && ax ? "已授权，点「刷新窗口」更新列表" :
      "找不到 DesktopPilot？点「定位应用」，在系统设置点＋添加，授权后重启"
    banner.stringValue = "录屏 \(screen ? "✓" : "未授权")  ·  辅助功能 \(ax ? "✓" : "未授权")  ·  " + hint
    banner.toolTip = Bundle.main.bundlePath
  }

  @objc func reload() {
    guard active == nil else { return }
    loadAddresses()
    picker.removeAllItems()
    picker.addItem(withTitle: "内置测试窗口")
    monitors = DesktopTarget.Display.available()
    for monitor in monitors { picker.addItem(withTitle: "桌面 · " + monitor.label) }
    targets = []
    updatePermissionBanner()
    if let rows = try? DesktopWindows.visible() {
      for w in rows {
        guard let pid = w["pid"] as? Int32, let id = w["xid"] as? UInt32,
          let name = w["title"] as? String else { continue }
        targets.append((pid, id, name))
        let label = name.isEmpty ? (w["app"] as? String ?? "") : name
        picker.addItem(withTitle: "\(label.prefix(40))  #\(id)")
      }
    }
    selection()
  }

  func selectDefaultDisplay() {
    guard active == nil, addresses.numberOfItems > 0,
      let index = monitors.firstIndex(where: { $0.primary }) else { return }
    picker.selectItem(at: index + 1)
    selection()
  }

  // Only the explicit startup preference may skip the interactive prompt.
  fileprivate func startPrimary(ip: String, control: Bool, sendCopies: Bool, lockControl: Bool) -> Bool {
    guard active == nil, panel.sheetParent == nil, addresses.itemTitles.contains(ip) else { return false }
    selectDefaultDisplay()
    guard selectedMonitor?.primary == true else { return false }
    addresses.selectItem(withTitle: ip)
    clipboard.state = .off
    sound.state = .off
    allow.state = control ? .on : .off
    copyOut.state = control && sendCopies ? .on : .off
    allowLock = control && lockControl
    beginShare(automatic: true)
    return active != nil
  }

  @objc func toggle() { beginShare(automatic: false) }

  private func beginShare(automatic: Bool) {
    if active != nil {
      stop()
      reload()
      return
    }
    do {
      let target: Target
      if picker.indexOfSelectedItem == 0 {
        target = demo
      } else if let monitor = selectedMonitor {
        guard direct.state == .on, CGPreflightScreenCaptureAccess(),
          allow.state != .on || (AXIsProcessTrusted() && CGPreflightPostEventAccess()) else {
          status.stringValue = "请授权屏幕录制，控制还需辅助功能"
          return
        }
        if !automatic {
          let alert = NSAlert()
          alert.messageText = allow.state == .on ? "允许远程控制整台 Mac？" : "共享选定显示器？"
          alert.informativeText = monitor.label +
            (monitors.count == 1 ? "\n单屏 Mac 拔插显示器时，共享可在主屏和系统无头桌面之间继续。" : "") + "\n通过邀请或密码登录的人可以看到此屏幕的全部内容，包括通知。" +
            (copyOut.state == .on ? "新复制的文本会发送到控制端，可能包含密码或验证码。" : "") +
            (clipboard.state == .on ? "对方可以读取或覆盖剪贴板文本，其中可能包含密码或验证码。" : "") +
            (sound.state == .on ? "还会听到其他应用的声音和通知音，不采集麦克风。" : "") +
            (allow.state == .on ? "对方还能操作鼠标键盘、访问文件和运行程序。键盘跟随系统焦点，可能作用于其他屏幕。仅把邀请交给可信设备。按 ⌃⌥Esc 停止。" : "")
          alert.addButton(withTitle: "取消")
          alert.addButton(withTitle: allow.state == .on ? "允许并共享" : "只读共享")
          guard alert.runModal() == .alertSecondButtonReturn else { return }
        }
        guard DesktopTarget.Display.matchesCurrentLayout(monitors) else {
          reload()
          status.stringValue = "显示器已变更，请重新选择并共享"
          return
        }
        target = try DesktopTarget(display: monitor, showCursor: allow.state != .on)
      } else {
        let (pid, id, name) = targets[picker.indexOfSelectedItem - 1 - monitors.count]
        target = try AXTarget(pid: pid, windowID: id, title: name)
      }
      var scope: WindowScope?
      aiDesktop = false
      if aiMode {
        let info = try target.info()
        let alert = NSAlert()
        alert.messageText = allow.state == .on ? "允许 AI 操作窗口？" : "共享给 AI 查看？"
        alert.informativeText = (info["title"] as? String ?? "") + "\nAI 将获取画面、控件名称、类型、位置和状态。画面与标签可能含敏感信息。" +
          (allow.state == .on ? "AI 可填写文本和点击控件，包括提交表单。" : "") +
          "\n仅限一个客户端，15 分钟后失效。点菜单栏的停止共享可撤销邀请。"
        alert.addButton(withTitle: "取消")
        alert.addButton(withTitle: allow.state == .on ? "允许 AI 操作" : "只读共享")
        let multi = NSButton(checkboxWithTitle: "扩展到桌面可见窗口（含新窗口）", target: nil, action: nil)
        multi.state = .off
        multi.sizeToFit()
        if target !== demo { alert.accessoryView = multi }
        guard alert.runModal() == .alertSecondButtonReturn else { return }
        if target !== demo && multi.state == .on {
          let confirm = NSAlert()
          confirm.messageText = "允许 AI 跨应用访问可见窗口？"
          confirm.informativeText = "本次邀请将包括桌面上符合条件的窗口和新打开的窗口。窗口标题、画面与控件可能包含敏感信息。请先关闭私人窗口。" +
            (allow.state == .on ? "AI 可跨应用填写表单、点击和提交。" : "本次只读。")
          confirm.addButton(withTitle: "取消")
          confirm.addButton(withTitle: "确认共享多个窗口")
          guard confirm.runModal() == .alertSecondButtonReturn else { return }
          scope = DesktopWindows.scope
          aiDesktop = true
        }
      } else if target === demo && CommandLine.arguments.contains("--demo-pair") {
        let other = Demo(title: "DesktopPilot Demo 2")
        let window = NSWindow(contentRect: other.view.bounds, styleMask: [.titled],
          backing: .buffered, defer: false)
        window.title = other.title
        window.isReleasedWhenClosed = false
        window.contentView = other.view
        window.setFrameOrigin(NSPoint(x: panel.frame.maxX - 215, y: panel.frame.minY))
        window.orderFrontRegardless()
        second = window
        let demos = [demo, other]
        scope = WindowScope(name: "demo", list: { try demos.map { try $0.info() } }) { id in
          guard let match = demos.first(where: { $0.view.window?.windowNumber == Int(id) })
          else { throw PilotError.stopped }
          return match
        }
      } else if target !== demo && desktop.state == .on {
        scope = DesktopWindows.scope
      }
      let session = LiveSession(target, write: allow.state == .on, scope: scope,
        pixelsOnly: direct.state == .on && !aiMode, remoteControl: allow.state == .on, entireDesktop: entireDesktop)
      let mode = allow.state == .on ? "可操作" : "只读"
      let sharing = selectedMonitor?.label ?? (scope == nil ? "单窗口" : (target === demo ? "双窗口演示" : "所有可见窗口"))
      session.onSelection = { [weak self] info in
        let title = info["title"] as? String ?? ""
        self?.status.stringValue = "\(sharing) · \(mode) · \(title)"
      }
      let dir = "/tmp/DesktopPilot-" + UUID().uuidString
      guard mkdir(dir, 0o700) == 0 else { throw PilotError.stopped }
      directory = dir
      let socket = dir + "/live.sock"
      let publish = entireDesktop && allow.state == .on && copyOut.state == .on

      let streams = direct.state == .on && !aiMode ? LocalSocket.Streams(
        request: { [weak self] fd, req in
          guard let self, self.active === session else { return ["ok":false] }
          let controller = req["nativeController"] as? Bool == true
          if self.resident {
            self.refreshConsole()
            guard self.permitsView(controller) else { return ["ok":false, "error":"unstable_window"] }
            self.wakeDisplayIfNeeded(fd, controller: controller)
          }
          let boundary = self.consoleEpoch
          let follow = publish && !self.screenLocked && !session.displayPaused && req["follow"] as? Bool == true
          if !follow { self.watchers[fd] = nil }
          else if self.watchers[fd] == nil { self.watchers[fd] = ClipboardChanges(.general) }
          var request = req
          if self.screenLocked { request["locked"] = true }
          var reply = await session.view(fd, request)
          guard boundary == self.consoleEpoch, self.active === session else {
            return ["ok":false, "error":"unstable_window"]
          }
          guard publish, !self.screenLocked, !session.displayPaused,
            reply["control"] as? Bool == true, reply["desktop"] as? Bool == true else {
            self.watchers[fd] = nil
            return reply
          }
          reply["copyOut"] = true
          if let text = self.watchers[fd]?.take(excluding: self.clipboardVersion) { reply["copied"] = text }
          return reply
        },
        closed: { [weak self] fd in
          if let self, self.active === session {
            self.watchers[fd] = nil
            if self.wakeOwner == fd { self.releaseDisplayWake() }
          }
          session.removeViewer(fd)
        }) : nil
      server = try LocalSocket(path: socket, streams: streams, onDisconnect: { session.disconnect() }) { req in await session.dispatch(req) }
      if direct.state == .on {
        try startDirect(socket, exportTo: demoExport && target === demo ? dir + "/invite" : nil)
      }
      direct.isEnabled = false
      addresses.isEnabled = false
      active = session
      ai.isEnabled = false
      start.title = "停止共享"
      dismiss.title = "关闭并继续共享"
      picker.isEnabled = false
      refresh.isEnabled = false
      allow.isEnabled = false
      desktop.isEnabled = false
      session.onSelection?(try target.info())
      path.stringValue = listener == nil ? socket : "关闭面板后在首页查看地址和临时密码，或直接复制邀请。"
      if aiMode {
        installStopControls()
        path.stringValue = (aiDesktop ? "多窗口 AI" : "单窗口 AI") + " · 15 分钟有效。点菜单栏「停止共享」撤销。" +
          (allow.state == .on ? "也可按 ⌃⌥Esc。" : "")
      }
      if entireDesktop {
        copyOut.isEnabled = false
        clipboard.isEnabled = false
        if let listener, direct.state == .on, allow.state == .on, !aiMode {
          Self.inputOwner = self
          dp_direct_input(listener, pilotSubmitInput)
          chatWindows = Task { [weak self, weak session] in
            await ChatWindows().run {
              guard let self, let session, self.active === session else { return false }
              return !session.displayPaused && !self.screenLocked && self.canResumeDesktop &&
                self.suspendedBy.isEmpty && self.allow.state == .on
            }
          }
        }
        if let listener, direct.state == .on, allow.state == .on, clipboard.state == .on {
          Self.clipboardGeneration &+= 1
          Self.clipboardOwner = self
          dp_direct_clipboard(listener, Self.clipboardGeneration, pilotClipRead, pilotClipWrite)
        }
        sound.isEnabled = false
        if sound.state == .on, let monitor = selectedMonitor { startAudio(monitor.id) }
        session.onModeChange = { [weak self, weak session] in
          guard let self, let session, self.active === session else { return }
          self.displaySleeping()
          self.displayChanged()
        }
        observeDisplayChanges(automatic: automatic, lockControl: allowLock)
        installStopControls()
        path.stringValue = "点击菜单栏的「停止共享」结束。" + (allow.state == .on ? "也可在本机按 Control + Option + Esc。" : "")
      }
      if target === demo && !aiMode {
        try (socket + "\n").write(
          toFile: NSHomeDirectory() + "/Library/Caches/DesktopPilot-Rust-demo.socket", atomically: true,
          encoding: .utf8)
      }
    } catch {
      stop()
      selection()
      status.stringValue = "共享失败，请检查权限及直连端口是否被占用。"
    }
  }
  // Only the currently authorized session may touch the pasteboard. The
  // generation survives App recreation, unlike an allocator's handle address.
  fileprivate static func clipboardAccess(_ generation: UInt64) -> App? {
    guard generation == clipboardGeneration, let host = clipboardOwner, host.active != nil,
      host.listener != nil, host.entireDesktop, host.direct.state == .on, host.allow.state == .on,
      host.clipboard.state == .on else { return nil }
    return host
  }

  fileprivate func readClipboard() -> String? {
    Self.readText(.general, excluding: clipboardVersion)
  }

  static func readText(_ board: NSPasteboard, excluding clipboardVersion: Int?) -> String? {
    let version = board.changeCount
    guard version != clipboardVersion,
      board.availableType(from: [.init("org.nspasteboard.ConcealedType"),
        .init("org.nspasteboard.TransientType"), .init("org.nspasteboard.AutoGeneratedType")]) == nil,
      let text = board.string(forType: .string), version == board.changeCount,
      validClipText(text) else { return nil }
    return text
  }

  // Keep the authorized listener only for an explicitly configured startup share.
  // Sleep, user switching and screen locking can overlap and wake in any order.
  private var resident = false
  private var suspendedBy = Set<Notification.Name>()
  private static let locked = Notification.Name("com.apple.screenIsLocked")
  private static let unlocked = Notification.Name("com.apple.screenIsUnlocked")
  private var watchers: [Int32: ClipboardChanges] = [:]

  private var allowLock = false
  private var screenLocked = false
  private var consoleEpoch: UInt64 = 0
  private var onConsole = false
  private var lastWake = -Double.infinity
  private var lastConsoleCheck = -Double.infinity

  private var wakeAssertion = IOPMAssertionID(0)
  private var wakeOwner: Int32?
  private var lastWakeRequest = -Double.infinity

  // A headless display can report CGDisplayIsAsleep == 0 even when powerd
  // has blanked the login window. Require the same consent as lock control.
  func shouldWakeDisplay(controller: Bool, asleep: Bool) -> Bool {
    resident && allowLock && controller && canResumeDesktop && (screenLocked || asleep)
  }

  private func releaseDisplayWake() {
    if wakeAssertion != 0 { _ = IOPMAssertionRelease(wakeAssertion) }
    wakeAssertion = 0
    wakeOwner = nil
    lastWake = -Double.infinity
    lastWakeRequest = -Double.infinity
  }

  private func wakeDisplayIfNeeded(_ fd: Int32, controller: Bool) {
    guard controller, let display = boundDisplay,
      shouldWakeDisplay(controller: controller, asleep: CGDisplayIsAsleep(display.id) != 0)
    else { return }
    let now = ProcessInfo.processInfo.systemUptime
    if wakeOwner != fd { releaseDisplayWake() }
    wakeOwner = fd
    lastWakeRequest = now
    guard now - lastWake >= 4 else { return }
    lastWake = now
    // Refresh the existing assertion. Never inject a key or mouse event.
    let result = IOPMAssertionDeclareUserActivity("DesktopPilot remote viewer" as CFString,
      kIOPMUserActiveLocal, &wakeAssertion)
    if result != kIOReturnSuccess {
      releaseDisplayWake()
      wakeOwner = fd
      lastWake = now
      lastWakeRequest = now
    }
  }

  private func refreshConsole(force: Bool = false) {
    let now = ProcessInfo.processInfo.systemUptime
    guard force || now - lastConsoleCheck >= 0.3 else { return }
    lastConsoleCheck = now
    let state = CGSessionCopyCurrentDictionary() as? [String:Any]
    onConsole = state?[kCGSessionOnConsoleKey as String] as? Bool == true
    if state?["CGSSessionScreenIsLocked"] as? Bool == true && !screenLocked {
      screenLocked = true
      consoleEpoch &+= 1
      displaySleeping()
    }
    if !canResumeDesktop && active?.displayPaused == false { displaySleeping() }
  }

  @objc func sessionChanged(_ note: Notification) {
    guard resident, active != nil else { return }
    releaseDisplayWake()
    switch note.name {
    case Self.locked: screenLocked = true
    case Self.unlocked: screenLocked = false
    case NSWorkspace.didWakeNotification: suspendedBy.remove(NSWorkspace.willSleepNotification)
    case NSWorkspace.sessionDidBecomeActiveNotification:
      suspendedBy.remove(NSWorkspace.sessionDidResignActiveNotification)
    default: suspendedBy.insert(note.name)
    }
    consoleEpoch &+= 1
    // Discard any pending capture, keyboard/drag state and clipboard baseline
    // across both lock and unlock. Rebind only after stable display samples.
    NSLog("DesktopPilot: console change %@", note.name.rawValue)
    displaySleeping()
    lastConsoleCheck = -Double.infinity
  }

  var canResumeDesktop: Bool {
    !resident || (onConsole && suspendedBy.isEmpty && (!screenLocked || allowLock))
  }

  func permitsView(_ nativeController: Bool) -> Bool {
    canResumeDesktop && (!screenLocked || nativeController)
  }

  private var boundDisplay: DesktopTarget.Display?
  private var pendingDisplay: DesktopTarget.Display?
  private var displayTimer: Timer?

  func observeDisplayChanges(automatic: Bool = false, lockControl: Bool = false) {
    resident = automatic
    allowLock = automatic && lockControl && allow.state == .on
    if resident {
      let center = NSWorkspace.shared.notificationCenter
      for name in [NSWorkspace.willSleepNotification, NSWorkspace.didWakeNotification,
                   NSWorkspace.sessionDidResignActiveNotification, NSWorkspace.sessionDidBecomeActiveNotification] {
        center.addObserver(self, selector: #selector(sessionChanged(_:)), name: name, object: nil)
      }
      for name in [Self.locked, Self.unlocked] {
        DistributedNotificationCenter.default().addObserver(self, selector: #selector(sessionChanged(_:)),
          name: name, object: nil, suspensionBehavior: .deliverImmediately)
      }
      refreshConsole(force: true)
    }
    boundDisplay = selectedMonitor
    NotificationCenter.default.addObserver(self, selector: #selector(displayChanged),
      name: NSApplication.didChangeScreenParametersNotification, object: nil)
    // Some adapters finalize their new mode after the last AppKit notification.
    let timer = Timer(timeInterval: 0.6, target: self, selector: #selector(displayChanged),
                      userInfo: nil, repeats: true)
    timer.tolerance = 0.1
    displayTimer = timer
    RunLoop.main.add(timer, forMode: .common)
  }

  @objc private func displaySleeping() {
    guard let session = active, entireDesktop else { return }
    pendingDisplay = nil
    watchers.removeAll()
    session.pauseDisplay()
    audioCapture?.stop()
    audioCapture = nil
    status.stringValue = "保留共享 · 等待显示器就绪"
  }

  @objc private func displayChanged() {
    guard let session = active, let original = selectedMonitor else { return }
    if resident { refreshConsole(force: true) }
    if wakeOwner != nil && (!canResumeDesktop ||
      ProcessInfo.processInfo.systemUptime - lastWakeRequest > 8) {
      releaseDisplayWake()
    }
    guard canResumeDesktop else {
      if !session.displayPaused { displaySleeping() }
      return
    }
    let layout = DesktopTarget.Display.available()
    let candidate = original.replacement(in: layout, singleAtStart: monitors.count == 1)
    guard layout.count == NSScreen.screens.count, let candidate,
      CGDisplayIsAsleep(candidate.id) == 0 else {
      if !session.displayPaused { displaySleeping() }
      pendingDisplay = nil
      return
    }
    if !session.displayPaused && candidate == boundDisplay { return }
    if !session.displayPaused { displaySleeping() }
    // Two matching observations avoid binding a transient zero/low-resolution mode.
    guard pendingDisplay == candidate else { pendingDisplay = candidate; return }
    guard let target = try? DesktopTarget(display: candidate, showCursor: allow.state != .on)
    else { return }
    session.resumeDisplay(target)
    NSLog("DesktopPilot: desktop capture resumed")
    boundDisplay = candidate
    pendingDisplay = nil
    picker.selectedItem?.title = "桌面 · " + candidate.label
    status.stringValue = candidate.label + (allow.state == .on ? " · 可操作" : " · 只读")
    if sound.state == .on { startAudio(candidate.id) }
  }

  private func startAudio(_ displayID: CGDirectDisplayID) {
    let capture = SystemCapture()
    audioCapture = capture
    sound.title = "正在连接系统声音…"
    capture.receive = { [weak self, weak capture] bytes in
      // Serialize with invite() and stop(). A delayed callback from an old
      // stream can never borrow a new invitation's handle.
      guard let self, let capture, self.audioCapture === capture, let listener = self.listener else { return }
      guard let bytes else {
        self.audioCapture = nil
        dp_direct_audio(listener, nil, 1)
        capture.stop()
        self.sound.state = .off
        self.sound.title = "声音不可用 · 请检查录制权限"
        return
      }
      if bytes.isEmpty { self.sound.title = "正在共享系统声音" }
      bytes.withUnsafeBytes { raw in
        dp_direct_audio(listener, raw.bindMemory(to: UInt8.self).baseAddress, UInt(raw.count))
      }
    }
    Task { await capture.start(displayID) }
  }

  private func installStopControls() {
    let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    item.button?.title = "🔴 停止共享"
    item.button?.target = self
    item.button?.action = #selector(endDesktop)
    stopItem = item
    NSWorkspace.shared.notificationCenter.addObserver(self,
      selector: entireDesktop ? #selector(displaySleeping) : #selector(endDesktop),
      name: NSWorkspace.screensDidSleepNotification, object: nil)
    if !resident {
      for name in [NSWorkspace.willSleepNotification, NSWorkspace.sessionDidResignActiveNotification] {
        NSWorkspace.shared.notificationCenter.addObserver(self, selector: #selector(endDesktop),
          name: name, object: nil)
      }
      DistributedNotificationCenter.default().addObserver(self, selector: #selector(endDesktop),
        name: Self.locked, object: nil)
    }
    guard allow.state == .on else { return }
    let emergency: (NSEvent) -> Bool = { event in
      event.keyCode == 53 && event.modifierFlags.contains([.control, .option])
    }
    globalKey = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] event in
      if emergency(event) { self?.endDesktop() }
    }
    localKey = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
      if emergency(event) { self?.endDesktop(); return nil }
      return event
    }
  }

  @objc private func endDesktop() {
    guard stopItem != nil else { return }
    stop()
    selection()
  }

  @objc func shutdown() { stop() }
  func stop() {
    chatWindows?.cancel()
    chatWindows = nil
    releaseDisplayWake()
    resident = false
    allowLock = false
    screenLocked = false
    suspendedBy.removeAll()
    watchers.removeAll()
    NSWorkspace.shared.notificationCenter.removeObserver(self)
    DistributedNotificationCenter.default().removeObserver(self)
    displayTimer?.invalidate()
    displayTimer = nil
    boundDisplay = nil
    pendingDisplay = nil
    NotificationCenter.default.removeObserver(self, name: NSApplication.didChangeScreenParametersNotification, object: nil)
    aiWatch?.invalidate()
    aiWatch = nil
    ai.state = .off
    ai.isHidden = true
    webButton.isHidden = false
    copyOut.state = .off
    copyOut.isEnabled = false
    if Self.inputOwner === self { Self.inputOwner = nil }
    if Self.clipboardOwner === self { Self.clipboardOwner = nil }
    clipboard.state = .off
    clipboard.isEnabled = false
    if let item = stopItem {
      NSStatusBar.system.removeStatusItem(item)
      stopItem = nil
    }
    if let localKey { NSEvent.removeMonitor(localKey); self.localKey = nil }
    if let globalKey { NSEvent.removeMonitor(globalKey); self.globalKey = nil }
    audioCapture?.stop()
    audioCapture = nil
    sound.title = "共享系统声音（不含麦克风）"
    sound.state = .off
    if let listener {
      dp_direct_stop(listener)
      self.listener = nil
    }
    if let clipboardVersion, NSPasteboard.general.changeCount == clipboardVersion {
      NSPasteboard.general.clearContents()
    }
    webButton.isEnabled = false
    webButton.title = "复制浏览器链接"
    fingerprint.stringValue = ""
    clipboardVersion = nil
    direct.state = .off
    direct.isEnabled = addresses.numberOfItems > 0
    addresses.isEnabled = false
    copyButton.isEnabled = false
    copyButton.title = "复制邀请"
    invitation.stringValue = ""
    second?.close()
    second = nil
    active?.stop()
    active = nil
    server?.stop()
    server = nil
    if let directory {
      let file = NSHomeDirectory() + "/Library/Caches/DesktopPilot-Rust-demo.socket"
      if (try? String(contentsOfFile: file, encoding: .utf8)) == directory + "/live.sock\n" {
        try? FileManager.default.removeItem(atPath: file)
      }
      try? FileManager.default.removeItem(atPath: directory + "/invite")
      rmdir(directory)
    }
    directory = nil
    picker.isEnabled = true
    refresh.isEnabled = true
    allow.isEnabled = true
    start.title = "开始共享"
    dismiss.title = "关闭"
  }
  #if EMBEDDED
  func windowShouldClose(_ sender: NSWindow) -> Bool {
    sender.sheetParent?.endSheet(sender)
    return false
  }
  #else
  func windowWillClose(_ notification: Notification) {
    if let closed = notification.object as? NSWindow, closed === panel { stop() }
  }
  func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
  func applicationWillTerminate(_ note: Notification) { stop() }
  #endif
}
// Start from the current change count, so connection and reconnection never
// export clipboard history. Read only after an authorized viewer subscribes.
@MainActor final class ClipboardChanges {
  private let board: NSPasteboard
  private var version: Int
  init(_ board: NSPasteboard) { self.board = board; version = board.changeCount }
  func take(excluding: Int?) -> String? {
    let current = board.changeCount
    guard current != version else { return nil }
    version = current
    return App.readText(board, excluding: excluding)
  }
}

func validClipText(_ text: String) -> Bool {
  guard (1...2048).contains(text.utf8.count), !text.utf8.contains(0) else { return false }
  let lower = text.lowercased()
  return !lower.contains("pilot+ai://") && !lower.contains("pilot+file://") && !lower.contains("pilot+relay://") && !lower.contains("pilot+tls://") && !lower.contains("pilot://") && !lower.contains("#web=")
}

// Rust calls these only on a connection worker. Check the grant on the main
// queue after any pending stop event. Rust frees each returned strdup pointer.
private func pilotSubmitInput(_ generation: UInt64, _ width: UInt32, _ height: UInt32,
                              _ ptr: UnsafePointer<CChar>?) -> Int32 {
  guard !Thread.isMainThread else { return 0 }
  let events = ptr.flatMap {
    try? JSONSerialization.jsonObject(with: Data(bytes: $0, count: strlen($0))) as? [Object]
  }
  return DispatchQueue.main.sync {
    App.submitInput(generation, width, height, events) ? 1 : 0
  }
}

private func pilotClipRead(_ generation: UInt64) -> UnsafeMutablePointer<CChar>? {
  guard !Thread.isMainThread else { return nil }
  let text = DispatchQueue.main.sync { App.clipboardAccess(generation)?.readClipboard() }
  guard let text else { return nil }
  return strdup(text)
}

private func pilotClipWrite(_ generation: UInt64, _ ptr: UnsafePointer<CChar>?) -> Int32 {
  guard !Thread.isMainThread, let ptr, let text = String(validatingUTF8: ptr),
    validClipText(text) else { return 0 }
  return DispatchQueue.main.sync {
    guard App.clipboardAccess(generation) != nil else { return 0 }
    let board = NSPasteboard.general
    board.clearContents()
    return board.setString(text, forType: .string) ? 1 : 0
  }
}

#if EMBEDDED
@MainActor private var embedded: App?

// The listener is owned exclusively by the AppKit main actor.
@_cdecl("pilot_access")
public func pilotAccess(_ id: UInt32) -> UnsafeMutablePointer<CChar>? {
  let issue: @MainActor () -> UInt = {
    guard let app = embedded, !app.aiMode, let handle = app.listener,
          let result = dp_direct_access(handle, id) else { return 0 }
    return UInt(bitPattern: result)
  }
  let raw = Thread.isMainThread ? MainActor.assumeIsolated { issue() }
    : DispatchQueue.main.sync { issue() }
  return UnsafeMutablePointer<CChar>(bitPattern: raw)
}

@_cdecl("pilot_access_free")
public func pilotAccessFree(_ ptr: UnsafeMutablePointer<CChar>?) {
  if let ptr { dp_release(ptr) }
}

@_cdecl("pilot_relay_status")
public func pilotRelayStatus() -> Int32 {
  let query: @MainActor () -> Int32 = {
    guard let app = embedded, !app.aiMode, let handle = app.listener else { return -1 }
    return dp_direct_relay_status(handle)
  }
  return Thread.isMainThread ? MainActor.assumeIsolated { query() }
    : DispatchQueue.main.sync { query() }
}

@_cdecl("pilot_share_active")
public func shareActive() -> Int32 {
  if Thread.isMainThread {
    return MainActor.assumeIsolated { embedded?.active == nil ? 0 : 1 }
  }
  return DispatchQueue.main.sync { embedded?.active == nil ? 0 : 1 }
}

@MainActor private func prepareHost() {
    if embedded == nil {
      let host = App()
      embedded = host
      NotificationCenter.default.addObserver(host, selector: #selector(App.shutdown),
        name: NSApplication.willTerminateNotification, object: nil)
      host.applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    } else if let host = embedded {
      if host.active == nil { host.reload() }
    }
}

@_cdecl("pilot_start_primary")
public func startPrimary(_ address: UInt32, _ control: Int32, _ sendCopies: Int32, _ lockControl: Int32) -> Int32 {
  let ip = [24, 16, 8, 0].map { String((address >> $0) & 255) }.joined(separator: ".")
  let start: @MainActor () -> Int32 = {
    prepareHost()
    return embedded?.startPrimary(ip: ip, control: control == 1, sendCopies: sendCopies == 1, lockControl: lockControl == 1) == true ? 1 : 0
  }
  return Thread.isMainThread ? MainActor.assumeIsolated { start() }
    : DispatchQueue.main.sync { start() }
}

// Flutter may call from the Dart isolate, AppKit always runs on the main queue.
@_cdecl("pilot_show_share")
public func showShare() {
  DispatchQueue.main.async {
    guard let parent = NSApp.windows.first(where: { $0.identifier?.rawValue == "DesktopPilotMain" }),
      parent.attachedSheet == nil else { return }
    prepareHost()
    guard let host = embedded, host.panel.sheetParent == nil else { return }
    host.selectDefaultDisplay()
    parent.beginSheet(host.panel)
  }
}

@_cdecl("pilot_stop_share")
public func stopShare() {
  DispatchQueue.main.async {
    guard let host = embedded else { return }
    host.stop()
    host.panel.sheetParent?.endSheet(host.panel)
  }
}
#endif

// Only attach the system audio output. Screen capture remains on the existing
// request-driven path, and this stream never opens a microphone.
private final class SystemCapture: NSObject, SCStreamOutput, SCStreamDelegate {
  @MainActor var receive: ((Data?) -> Void)?
  @MainActor private var stream: SCStream?
  private let queue = DispatchQueue(label: "DesktopPilot.audio.capture")
  private var converter: AVAudioConverter?
  private let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 24000,
    channels: 1, interleaved: true)!

  @MainActor func start(_ displayID: CGDirectDisplayID) async {
    do {
      let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
      guard receive != nil else { return }
      guard let display = content.displays.first(where: { $0.displayID == displayID }) else {
        throw PilotError.unstable_window
      }
      let config = SCStreamConfiguration()
      config.capturesAudio = true
      config.excludesCurrentProcessAudio = true
      config.sampleRate = 48000
      config.channelCount = 1
      config.width = 16
      config.height = 16
      config.minimumFrameInterval = CMTime(value: 1, timescale: 1)
      let filter = SCContentFilter(display: display, excludingWindows: [])
      let source = SCStream(filter: filter, configuration: config, delegate: self)
      try source.addStreamOutput(self, type: .audio, sampleHandlerQueue: queue)
      try await source.startCapture()
      guard receive != nil else {
        try? await source.stopCapture()
        return
      }
      stream = source
      receive?(Data())
    } catch {
      receive?(nil)
    }
  }

  @MainActor func stop() {
    receive = nil
    if let stream {
      self.stream = nil
      Task { try? await stream.stopCapture() }
    }
  }

  func stream(_ stream: SCStream, didStopWithError error: Error) {
    DispatchQueue.main.async { [weak self] in self?.receive?(nil) }
  }

  func stream(_ stream: SCStream, didOutputSampleBuffer sampleBuffer: CMSampleBuffer,
              of type: SCStreamOutputType) {
    guard type == .audio, sampleBuffer.isValid, sampleBuffer.dataReadiness == .ready,
      sampleBuffer.numSamples > 0 else { return }
    let bytes = convert(sampleBuffer)
    let timestamp = DispatchTime.now()
    DispatchQueue.main.async { [weak self] in
      guard let self, self.stream === stream,
        bytes == nil || DispatchTime.now() < timestamp + .milliseconds(200) else { return }
      self.receive?(bytes)
    }
  }

  // Keep the resampler's filter state between packets.
  private func convert(_ sample: CMSampleBuffer) -> Data? {
    guard let description = sample.formatDescription,
      sample.numSamples <= 48000 else { return nil }
    let source = AVAudioFormat(cmAudioFormatDescription: description)
    let count = AVAudioFrameCount(sample.numSamples)
    if converter?.inputFormat != source {
      converter = AVAudioConverter(from: source, to: format)
    }
    guard let converter, let input = AVAudioPCMBuffer(pcmFormat: source, frameCapacity: count),
      let output = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: count + 128) else { return nil }
    input.frameLength = count
    guard CMSampleBufferCopyPCMDataIntoAudioBufferList(sample, at: 0, frameCount: Int32(count),
      into: input.mutableAudioBufferList) == noErr else { return nil }
    var sent = false
    var error: NSError?
    let status = converter.convert(to: output, error: &error) { _, flag in
      if sent { flag.pointee = .noDataNow; return nil }
      flag.pointee = .haveData
      sent = true
      return input
    }
    guard status != .error, let pcm = output.int16ChannelData else { return nil }
    return Data(bytes: pcm[0], count: Int(output.frameLength) * 2)
  }
}

#if EMBEDDED
private final class AudioPlayback {
  static let shared = AudioPlayback()
  private let queue = DispatchQueue(label: "DesktopPilot.audio.playback")
  private let format = AVAudioFormat(standardFormatWithSampleRate: 24000, channels: 1)!
  private let engine = AVAudioEngine()
  private let player = AVAudioPlayerNode()
  private var generation = 0
  private var pending = 0

  private init() {
    engine.attach(player)
    engine.connect(player, to: engine.mainMixerNode, format: format)
  }

  func enqueue(_ data: Data) {
    let timestamp = DispatchTime.now()
    queue.async { [self] in
      if data.isEmpty {
        generation &+= 1
        pending = 0
        player.stop()
        engine.stop()
        return
      }
      guard DispatchTime.now() < timestamp + .milliseconds(200) else { return }
      let count = data.count / 2
      if !engine.isRunning || pending + count > 7200 {
        generation &+= 1
        pending = 0
        player.stop()
      }
      if !engine.isRunning {
        do { try engine.start() } catch { return }
      }
      guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(count)),
        let channel = buffer.floatChannelData?[0] else { return }
      buffer.frameLength = buffer.frameCapacity
      data.withUnsafeBytes { raw in
        for i in 0..<count {
          channel[i] = Float(raw.loadUnaligned(fromByteOffset: i * 2, as: Int16.self)) / 32768
        }
      }
      pending += count
      let current = generation
      player.scheduleBuffer(buffer, completionCallbackType: .dataPlayedBack) { [self] _ in
        queue.async { [self] in
          if generation == current { pending -= count }
        }
      }
      if !player.isPlaying { player.play() }
    }
  }
}

@_cdecl("pilot_audio_play")
public func playAudio(_ bytes: UnsafePointer<UInt8>?, _ length: Int32) {
  if length == 0 {
    AudioPlayback.shared.enqueue(Data())
  } else if let bytes, length > 0, length <= 14400, length % 2 == 0 {
    AudioPlayback.shared.enqueue(Data(bytes: bytes, count: Int(length)))
  }
}
#endif
