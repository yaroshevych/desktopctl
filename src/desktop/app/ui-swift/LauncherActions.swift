import AppKit
import Foundation
import SwiftUI
import UserNotifications

final class LauncherActionMenuPanel: NSPanel {
    weak var menuModel: LauncherModel?

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if let menuModel, handleActionMenuKeyEvent(event, model: menuModel) {
            return true
        }
        return super.performKeyEquivalent(with: event)
    }

    override func keyDown(with event: NSEvent) {
        if let menuModel, handleActionMenuKeyEvent(event, model: menuModel) {
            return
        }
        super.keyDown(with: event)
    }

    override func sendEvent(_ event: NSEvent) {
        if event.type == .keyDown,
           let menuModel,
           handleActionMenuKeyEvent(event, model: menuModel)
        {
            return
        }
        super.sendEvent(event)
    }
}

func handleActionMenuKeyEvent(_ event: NSEvent, model: LauncherModel) -> Bool {
    guard model.showActionsMenu else { return false }
    let modifiers = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
    let characters = event.charactersIgnoringModifiers?.lowercased()
    if modifiers == .command, characters == "k" {
        model.toggleActionsMenuFromKeyboard()
        return true
    }
    if modifiers == .command, characters == "," {
        model.openSettings()
        return true
    }
    if modifiers == .command, [36, 76].contains(event.keyCode) {
        model.openInTerminal()
        return true
    }
    if modifiers.isEmpty, characters == "s" {
        model.activateShareWindowContextShortcut()
        return true
    }
    if modifiers.isEmpty, characters == "r" {
        model.activateReadOnlyModeShortcut()
        return true
    }
    switch event.keyCode {
    case 53 where modifiers.isEmpty:
        _ = model.dismissActionsMenu()
        return true
    case 126:
        _ = model.moveActionsMenuFocus(delta: -1, escapeToPromptAtTop: true)
        return true
    case 125:
        _ = model.moveActionsMenuFocus(delta: 1, escapeToPromptAtTop: false)
        return true
    case 48 where modifiers == .shift || modifiers.isEmpty:
        let backwards = modifiers == .shift
        _ = model.moveActionsMenuFocus(
            delta: backwards ? -1 : 1,
            escapeToPromptAtTop: false
        )
        return true
    case 36 where modifiers.isEmpty, 76 where modifiers.isEmpty, 49 where modifiers.isEmpty:
        _ = model.activateActionsMenu()
        return true
    default:
        return false
    }
}

func handleLauncherTabEvent(_ event: NSEvent, model: LauncherModel) -> Bool {
    guard !model.showActionsMenu,
          model.renderState.screen != "Session",
          event.keyCode == 48
    else { return false }
    let modifiers = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
    guard modifiers.isEmpty || modifiers == .shift else { return false }
    model.moveSelection(modifiers == .shift ? -1 : 1)
    return true
}

struct LauncherActionMenuAnchor: NSViewRepresentable {
    @ObservedObject var model: LauncherModel

    func makeNSView(context: Context) -> NSView {
        NSView(frame: .zero)
    }

    func updateNSView(_ view: NSView, context: Context) {
        DispatchQueue.main.async {
            guard model.showActionsMenu else {
                hideActionMenuPanel()
                return
            }
            showActionMenuPanel(for: model, anchoredTo: view)
        }
    }
}

func showActionMenuPanel(for model: LauncherModel, anchoredTo anchor: NSView) {
    guard let window = anchor.window else { return }
    let panel: NSPanel
    if let actionMenuPanel {
        panel = actionMenuPanel
    } else {
        let nextPanel = LauncherActionMenuPanel(
            contentRect: NSRect(origin: .zero, size: launcherActionsMenuSize),
            styleMask: [.borderless],
            backing: .buffered,
            defer: false
        )
        nextPanel.isReleasedWhenClosed = false
        nextPanel.isFloatingPanel = true
        nextPanel.hidesOnDeactivate = false
        nextPanel.hasShadow = true
        nextPanel.backgroundColor = .clear
        nextPanel.isOpaque = false
        nextPanel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]

        let menuHosting = NSHostingView(rootView: LauncherActionsMenu(model: model))
        menuHosting.frame = NSRect(origin: .zero, size: launcherActionsMenuSize)
        menuHosting.autoresizingMask = [.width, .height]
        nextPanel.contentView = menuHosting
        nextPanel.menuModel = model
        actionMenuPanel = nextPanel
        panel = nextPanel
    }

    if actionMenuParent !== window {
        if let actionMenuParent {
            actionMenuParent.removeChildWindow(panel)
        }
        window.addChildWindow(panel, ordered: .above)
        actionMenuParent = window
    }

    let anchorInWindow = anchor.convert(anchor.bounds, to: nil)
    let anchorOnScreen = window.convertToScreen(anchorInWindow)
    let visibleFrame = window.screen?.visibleFrame ?? NSScreen.main?.visibleFrame
    let bounds = visibleFrame ?? NSRect(origin: .zero, size: launcherActionsMenuSize)
    var x = anchorOnScreen.maxX - launcherActionsMenuSize.width
    x = min(max(x, bounds.minX), bounds.maxX - launcherActionsMenuSize.width)
    let spacing: CGFloat = 8
    let belowY = anchorOnScreen.minY - launcherActionsMenuSize.height - spacing
    let aboveY = anchorOnScreen.maxY + spacing
    var y = belowY >= bounds.minY ? belowY : aboveY
    y = min(max(y, bounds.minY), bounds.maxY - launcherActionsMenuSize.height)

    panel.setFrame(
        NSRect(origin: NSPoint(x: x, y: y), size: launcherActionsMenuSize),
        display: true
    )
    panel.makeKeyAndOrderFront(nil)
}

func hideActionMenuPanel() {
    guard let actionMenuPanel else { return }
    actionMenuPanel.orderOut(nil)
    if let actionMenuParent {
        actionMenuParent.removeChildWindow(actionMenuPanel)
        if actionMenuParent.isVisible {
            actionMenuParent.makeKeyAndOrderFront(nil)
        }
    }
    actionMenuParent = nil
}

func refocusVisibleActionMenu() {
    guard let actionMenuPanel,
          actionMenuPanel.isVisible,
          model?.showActionsMenu == true
    else { return }
    actionMenuPanel.makeKeyAndOrderFront(nil)
}

