import AppKit
import Foundation
import SwiftUI
import UserNotifications

final class DesktopCtlNotificationDelegate: NSObject, UNUserNotificationCenterDelegate {
    var callback: NotificationActionCallback?

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        if response.actionIdentifier == UNNotificationDefaultActionIdentifier,
           let sessionID = response.notification.request.content.userInfo["session_id"] as? String,
           !sessionID.isEmpty {
            sessionID.withCString { pointer in
                callback?(pointer, sessionID.utf8.count)
            }
        }
        completionHandler()
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler:
            @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .sound])
    }
}

let notificationDelegate = DesktopCtlNotificationDelegate()

func postCompletionNotification(title: String, body: String, sessionID: String) {
    let center = UNUserNotificationCenter.current()

    let post = {
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        if !sessionID.isEmpty {
            content.userInfo = ["session_id": sessionID]
        }
        content.sound = .default

        let request = UNNotificationRequest(
            identifier: "completion-\(UUID().uuidString)",
            content: content,
            trigger: nil
        )
        center.add(request) { error in
            if let error {
                fputs("desktopctl: failed to post completion notification: \(error)\n", stderr)
            }
        }
    }

    center.getNotificationSettings { settings in
        switch settings.authorizationStatus {
        case .notDetermined:
            center.requestAuthorization(options: [.alert, .sound]) { granted, error in
                guard granted else {
                    if let error {
                        fputs("desktopctl: notification authorization failed: \(error)\n", stderr)
                    }
                    return
                }
                post()
            }
        case .authorized, .provisional, .ephemeral:
            post()
        case .denied:
            break
        @unknown default:
            break
        }
    }
}

@_cdecl("desktopctl_launcher_show_completion_notification")
public func desktopctl_launcher_show_completion_notification(
    _ title: UnsafePointer<CChar>?,
    _ body: UnsafePointer<CChar>?,
    _ sessionID: UnsafePointer<CChar>?
) {
    guard let titlePtr = title, let bodyPtr = body, let sessionIDPtr = sessionID else { return }
    let title = String(cString: titlePtr)
    let body = String(cString: bodyPtr)
    let sessionID = String(cString: sessionIDPtr)
    postCompletionNotification(title: title, body: body, sessionID: sessionID)
}

@_cdecl("desktopctl_launcher_set_notification_action_callback")
public func desktopctl_launcher_set_notification_action_callback(
    _ callback: NotificationActionCallback?
) {
    notificationDelegate.callback = callback
    UNUserNotificationCenter.current().delegate = notificationDelegate
}

public typealias LauncherSettingsChangedCallback =
    @convention(c) (Int32, Int32, Int32, Int32, Int32, Int32) -> Void

@_cdecl("desktopctl_launcher_start_settings_observer")
public func desktopctl_launcher_start_settings_observer(
    _ callback: LauncherSettingsChangedCallback?
) {
    guard Thread.isMainThread else { return }
    let center = DistributedNotificationCenter.default()
    if let launcherSettingsObserver {
        center.removeObserver(launcherSettingsObserver)
    }
    launcherSettingsObserver = center.addObserver(
        forName: Notification.Name("com.desktopctl.launcher.settings.changed"),
        object: nil,
        queue: .main
    ) { notification in
        guard let userInfo = notification.userInfo,
              let keyCode = (userInfo["key_code"] as? NSNumber)?.int32Value,
              let modifiers = (userInfo["modifiers"] as? NSNumber)?.int32Value,
              let renderKeyboardShortcuts =
                  (userInfo["render_keyboard_shortcuts"] as? NSNumber)?.int32Value,
              let useNativeNotifications =
                  (userInfo["use_native_notifications"] as? NSNumber)?.int32Value,
              let agent = (userInfo["agent_code"] as? NSNumber)?.int32Value,
              let terminal = (userInfo["terminal_code"] as? NSNumber)?.int32Value
        else { return }
        callback?(keyCode, modifiers, renderKeyboardShortcuts, useNativeNotifications, agent, terminal)
    }
}

@_cdecl("desktopctl_launcher_mount")
public func desktopctl_launcher_mount(
    _ parent: UnsafeMutableRawPointer?,
    _ callback: LauncherActionCallback?
) -> Bool {
    guard Thread.isMainThread, let parent else { return false }
    let parentView = Unmanaged<NSView>.fromOpaque(parent).takeUnretainedValue()

    let nextModel = LauncherModel()
    nextModel.callback = callback
    let nextHosting = NSHostingView(rootView: LauncherRootView(model: nextModel))
    nextHosting.frame = parentView.bounds
    nextHosting.autoresizingMask = [.width, .height]
    parentView.addSubview(nextHosting)
    model = nextModel
    hosting = nextHosting

    scrollWheelMonitor = NSEvent.addLocalMonitorForEvents(matching: .scrollWheel) { event in
        if event.window === nextHosting.window, event.scrollingDeltaY != 0 {
            nextModel.noteScrollWheel()
        }
        return event
    }
    actionMenuEventMonitor = NSEvent.addLocalMonitorForEvents(
        matching: [.leftMouseDown, .rightMouseDown]
    ) { event in
        if let actionMenuPanel, actionMenuPanel.isVisible, event.window !== actionMenuPanel {
            _ = nextModel.dismissActionsMenu()
        }
        return event
    }
    actionMenuKeyEventMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
        if let actionMenuPanel,
           actionMenuPanel.isVisible,
           nextModel.showActionsMenu
        {
            return handleActionMenuKeyEvent(event, model: nextModel) ? nil : event
        }
        return handleLauncherTabEvent(event, model: nextModel) ? nil : event
    }
    actionMenuActivationObserver = NotificationCenter.default.addObserver(
        forName: NSWindow.didBecomeKeyNotification,
        object: nil,
        queue: .main
    ) { notification in
        guard let parent = actionMenuParent,
              notification.object as AnyObject? === parent
        else { return }
        DispatchQueue.main.async {
            refocusVisibleActionMenu()
        }
    }
    return true
}

@_cdecl("desktopctl_launcher_set_snapshot")
public func desktopctl_launcher_set_snapshot(
    _ json: UnsafePointer<CChar>?,
    _ length: Int
) {
    guard let json, length >= 0 else { return }
    let data = Data(bytes: json, count: length)
    DispatchQueue.main.async {
        model?.applySnapshot(data)
    }
}

@_cdecl("desktopctl_launcher_unmount")
public func desktopctl_launcher_unmount() {
    guard Thread.isMainThread else { return }
    if let monitor = scrollWheelMonitor {
        NSEvent.removeMonitor(monitor)
        scrollWheelMonitor = nil
    }
    if let monitor = actionMenuEventMonitor {
        NSEvent.removeMonitor(monitor)
        actionMenuEventMonitor = nil
    }
    if let monitor = actionMenuKeyEventMonitor {
        NSEvent.removeMonitor(monitor)
        actionMenuKeyEventMonitor = nil
    }
    if let observer = actionMenuActivationObserver {
        NotificationCenter.default.removeObserver(observer)
        actionMenuActivationObserver = nil
    }
    hideActionMenuPanel()
    actionMenuPanel = nil
    hosting?.removeFromSuperview()
    hosting = nil
    model = nil
}

@_cdecl("desktopctl_launcher_focus_prompt")
public func desktopctl_launcher_focus_prompt() {
    guard Thread.isMainThread else { return }
    model?.focusPrompt()
}

@_cdecl("desktopctl_launcher_prepare_for_presentation")
public func desktopctl_launcher_prepare_for_presentation() {
    guard Thread.isMainThread else { return }
    model?.prepareForPresentation()
}

@_cdecl("desktopctl_launcher_move_selection")
public func desktopctl_launcher_move_selection(_ delta: Int) {
    guard Thread.isMainThread else { return }
    model?.moveSelection(delta)
}

@_cdecl("desktopctl_launcher_toggle_actions_menu")
public func desktopctl_launcher_toggle_actions_menu() {
    guard Thread.isMainThread else { return }
    model?.toggleActionsMenuFromKeyboard()
}

@_cdecl("desktopctl_launcher_move_actions_menu_focus")
public func desktopctl_launcher_move_actions_menu_focus(
    _ delta: Int,
    _ escapeTop: Bool
) -> Bool {
    guard Thread.isMainThread else { return false }
    return model?.moveActionsMenuFocus(delta: delta, escapeToPromptAtTop: escapeTop) ?? false
}

@_cdecl("desktopctl_launcher_dismiss_actions_menu")
public func desktopctl_launcher_dismiss_actions_menu() -> Bool {
    guard Thread.isMainThread else { return false }
    return model?.dismissActionsMenu() ?? false
}

@_cdecl("desktopctl_launcher_activate_actions_menu")
public func desktopctl_launcher_activate_actions_menu() -> Bool {
    guard Thread.isMainThread else { return false }
    return model?.activateActionsMenu() ?? false
}

@_cdecl("desktopctl_launcher_actions_menu_handles_navigation")
public func desktopctl_launcher_actions_menu_handles_navigation() -> Bool {
    guard Thread.isMainThread else { return false }
    return model?.showActionsMenu ?? false
}
