import AppKit

/// Keep the Flutter engine and the embedded host alive when the user closes
/// the main window. Programmatic teardown and Dock Quit still reach AppKit.
class MinimizingWindow: NSWindow {
  private var minimizeAfterFullScreen = false

  override func awakeFromNib() {
    super.awakeFromNib()
    configureCloseButton()
  }

  func configureCloseButton() {
    let button = standardWindowButton(.closeButton)
    button?.target = self
    button?.action = #selector(performClose(_:))
    button?.toolTip = "断开查看并最小化到 Dock，继续共享本机。右键 Dock 图标可退出。"
  }

  override func performClose(_ sender: Any?) {
    if let sheet = attachedSheet {
      sheet.performClose(sender)
      return
    }
    guard !isMiniaturized, !minimizeAfterFullScreen else { return }
    if styleMask.contains(.fullScreen) {
      minimizeAfterFullScreen = true
      NotificationCenter.default.addObserver(self, selector: #selector(leftFullScreen),
        name: NSWindow.didExitFullScreenNotification, object: self)
      toggleFullScreen(nil)
    } else {
      miniaturize(sender)
    }
  }

  @objc private func leftFullScreen() {
    NotificationCenter.default.removeObserver(self, name: NSWindow.didExitFullScreenNotification, object: self)
    minimizeAfterFullScreen = false
    miniaturize(nil)
  }

  func restoreFromDock() {
    if isMiniaturized { deminiaturize(nil) }
    makeKeyAndOrderFront(nil)
  }
}
