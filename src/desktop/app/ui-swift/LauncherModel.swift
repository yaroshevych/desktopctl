import AppKit
import Foundation
import SwiftUI
import UserNotifications

public typealias LauncherActionCallback = @convention(c) (
    UnsafePointer<CChar>?, Int
) -> Void
public typealias NotificationActionCallback = @convention(c) (
    UnsafePointer<CChar>?, Int
) -> Void

struct LauncherTask: Identifiable {
    let id: String
    let title: String
    let preview: String
    let status: String
    let unread: Bool
}

struct LauncherRenderState {
    var revision: UInt64 = 0
    var recentTasks: [LauncherTask] = []
    var allTasks: [LauncherTask] = []
    var historyTotal = 0
    var showAll = false
    var screen = "Launcher"
    var activeApp: String?
    var renderKeyboardShortcuts = true
    var sessionID = ""
    var sessionTitle = ""
    var sessionStatus = ""
    var terminalAvailable = false
    var continueLabel = "Pi"
    var messages: [(user: Bool, text: String)] = []
    var messagesFrom = 0
    var transcriptEpoch: UInt64 = 0

    var tasks: [LauncherTask] {
        showAll ? allTasks : recentTasks
    }

    var showsAllHistory: Bool {
        historyTotal > (showAll ? allTasks.count : recentTasks.count)
    }

    var additionalTaskCount: Int {
        max(0, historyTotal - (showAll ? allTasks.count : recentTasks.count))
    }
}

final class LauncherModel: ObservableObject {
    @Published private(set) var renderState = LauncherRenderState()
    @Published var prompt = ""
    @Published var focusGeneration = 0
    @Published var selectedTaskID: String?
    @Published var showAllFocused = false
    @Published var showActionsMenu = false
    @Published private(set) var actionsMenuFocusIndex: Int?
    @Published private(set) var actionsMenuFocusIsKeyboard = false
    @Published var shareWindowContext = true
    @Published var readOnlyMode = false
    @Published private(set) var isScrolling = false
    @Published private(set) var queuedFollowUps: [String] = []
    @Published private(set) var flushingFollowUps: [String] = []
    var scrollGeneration = 0
    var preserveScrollForNextSelection = false
    var queuedFollowUpsFlushPending = false
    var followUpRequestPending = false
    var pendingSnapshot: Data?
    var snapshotParsing = false
    #if LAUNCHER_MODEL_TESTS
    var snapshotParseCount = 0
    #endif
    var selectAfterHistoryCount: Int?
    var selectAfterHistoryID: String?
    var historyExpansionPending = false
    var callback: LauncherActionCallback?

    var displayedQueuedFollowUps: [String] {
        flushingFollowUps + queuedFollowUps
    }

    func applySnapshot(_ data: Data) {
        pendingSnapshot = data
        parsePendingSnapshot()
    }

    func parsePendingSnapshot() {
        guard !snapshotParsing, let data = pendingSnapshot else { return }
        pendingSnapshot = nil
        snapshotParsing = true
        #if LAUNCHER_MODEL_TESTS
        snapshotParseCount += 1
        #endif
        let showAll = renderState.showAll
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let next = Self.parseSnapshot(data, showAll: showAll)
            DispatchQueue.main.async {
                guard let self else { return }
                self.snapshotParsing = false
                if self.pendingSnapshot == nil, let next,
                   next.revision > self.renderState.revision {
                    self.commitSnapshot(next)
                }
                self.parsePendingSnapshot()
            }
        }
    }

    static func parseSnapshot(_ data: Data, showAll: Bool) -> LauncherRenderState? {
        guard let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return nil }

        var next = LauncherRenderState()
        next.revision = (root["revision"] as? NSNumber)?.uint64Value ?? 0
        next.showAll = showAll
        let rawScreen = root["screen"]
        if let value = rawScreen as? String {
            next.screen = value
        } else if let value = rawScreen as? [String: Any],
                  let session = value["Session"] as? [String: Any] {
            next.screen = "Session"
            next.showAll = false
            next.sessionID = session["id"] as? String ?? ""
            next.sessionTitle = session["title"] as? String ?? "Session"
            next.sessionStatus = session["status"] as? String ?? ""
            next.terminalAvailable = session["terminal_available"] as? Bool ?? false
            next.continueLabel = session["continue_label"] as? String ?? "Pi"
            next.messagesFrom = session["messages_from"] as? Int ?? 0
            next.transcriptEpoch = (session["transcript_epoch"] as? NSNumber)?.uint64Value ?? 0
            next.messages = (session["messages"] as? [[String: Any]] ?? []).compactMap { message in
                guard let text = message["text"] as? String else { return nil }
                return (message["user"] as? Bool ?? false, text)
            }
        }
        next.activeApp = root["active_app"] as? String
        next.renderKeyboardShortcuts = root["render_keyboard_shortcuts"] as? Bool ?? true

        let parseTasks: ([[String: Any]]) -> [LauncherTask] = { rows in
            rows.compactMap { row in
                guard let id = row["id"] as? String else { return nil }
                return LauncherTask(
                    id: id,
                    title: row["title"] as? String ?? "Untitled task",
                    preview: row["preview"] as? String ?? "",
                    status: row["status"] as? String ?? "",
                    unread: row["unread"] as? Bool ?? false
                )
            }
        }
        let recentRows = (root["recent"] as? [[String: Any]]) ?? []
        next.recentTasks = parseTasks(recentRows)
        next.allTasks = parseTasks((root["all"] as? [[String: Any]]) ?? recentRows)
        next.historyTotal = root["history_total"] as? Int ?? next.allTasks.count
        return next
    }

    func commitSnapshot(_ incoming: LauncherRenderState) {
        var next = incoming
        if next.screen == "Session", next.messagesFrom > 0 {
            guard next.sessionID == renderState.sessionID,
                  next.transcriptEpoch == renderState.transcriptEpoch,
                  next.messagesFrom <= renderState.messages.count else {
                emit(["type": "reset_transcript"])
                return
            }
            if next.messages.isEmpty && next.messagesFrom == renderState.messages.count {
                next.messages = renderState.messages
            } else {
                next.messages = Array(renderState.messages.prefix(next.messagesFrom)) + next.messages
            }
        }
        if next.sessionID != renderState.sessionID {
            queuedFollowUps.removeAll()
            flushingFollowUps.removeAll()
            queuedFollowUpsFlushPending = false
            followUpRequestPending = false
        }
        if next.sessionStatus == "Running" {
            // The controller accepted the request represented by the batch.
            flushingFollowUps.removeAll()
            queuedFollowUpsFlushPending = false
            followUpRequestPending = false
        } else if next.sessionStatus == "Failed" || next.sessionStatus == "Cancelled" {
            // Keep text recoverable if the controller could not start the batch.
            if !flushingFollowUps.isEmpty {
                queuedFollowUps.insert(contentsOf: flushingFollowUps, at: 0)
            }
            flushingFollowUps.removeAll()
            queuedFollowUpsFlushPending = false
            followUpRequestPending = false
        }
        if historyExpansionPending {
            if next.screen == "Launcher",
               next.allTasks.count > renderState.allTasks.count {
                // Keep the current rows visible while the native panel expands;
                // switch to the paged rows only after they have arrived.
                next.showAll = true
                historyExpansionPending = false
            } else if next.screen == "Session" {
                historyExpansionPending = false
                selectAfterHistoryID = nil
            }
        }
        renderState = next
        if next.screen == "Session" {
            emit(["type": "ack_transcript", "session_id": next.sessionID,
                  "epoch": next.transcriptEpoch, "count": next.messages.count])
        }
        if let previousCount = selectAfterHistoryCount, next.showAll,
           next.allTasks.count > previousCount {
            selectedTaskID = next.allTasks[previousCount].id
            selectAfterHistoryCount = nil
        }
        if let taskID = selectAfterHistoryID,
           next.showAll,
           next.tasks.contains(where: { $0.id == taskID }) {
            selectedTaskID = taskID
            selectAfterHistoryID = nil
        }
        if let selectedTaskID,
           !next.tasks.contains(where: { $0.id == selectedTaskID }) {
            self.selectedTaskID = nil
        }
        if showAllFocused && !next.showsAllHistory {
            showAllFocused = false
        }
    }

    func sendPrompt() {
        if showAllFocused, renderState.showsAllHistory {
            loadHistorySelectingNext()
            return
        }
        if renderState.screen != "Session",
           let selectedTaskID,
           let selected = renderState.tasks.first(where: { $0.id == selectedTaskID }) {
            open(selected)
            return
        }
        let value = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !value.isEmpty else { return }
        if renderState.screen == "Session", !renderState.sessionID.isEmpty {
            if renderState.sessionStatus == "Running"
                || queuedFollowUpsFlushPending
                || followUpRequestPending {
                queuedFollowUps.append(value)
            } else {
                followUpRequestPending = true
                emit([
                    "type": "follow_up",
                    "session_id": renderState.sessionID,
                    "prompt": value,
                    "share_context": shareWindowContext,
                    "read_only": readOnlyMode,
                ])
            }
        } else {
            emit([
                "type": "new_request",
                "prompt": value,
                "share_context": shareWindowContext,
                "read_only": readOnlyMode,
            ])
        }
        prompt = ""
    }

    func flushQueuedFollowUps() {
        guard renderState.screen == "Session",
              !renderState.sessionID.isEmpty,
              renderState.sessionStatus != "Running",
              !queuedFollowUps.isEmpty,
              !queuedFollowUpsFlushPending
        else { return }

        queuedFollowUpsFlushPending = true
        followUpRequestPending = true
        flushingFollowUps = queuedFollowUps
        queuedFollowUps.removeAll()
        let combinedPrompt = flushingFollowUps.joined(separator: "\n\n")
        emit([
            "type": "follow_up",
            "session_id": renderState.sessionID,
            "prompt": combinedPrompt,
            "share_context": shareWindowContext,
            "read_only": readOnlyMode,
        ])
    }

    func open(_ task: LauncherTask) {
        showAllFocused = false
        selectedTaskID = task.id
        emit(["type": "open_session", "session_id": task.id])
    }

    func moveSelection(_ delta: Int) {
        guard renderState.screen != "Session" else { return }

        if renderState.showsAllHistory {
            if showAllFocused {
                if delta > 0 {
                    loadHistorySelectingNext()
                } else if delta < 0 {
                    showAllFocused = false
                    if let last = renderState.tasks.last {
                        selectedTaskID = last.id
                    } else {
                        focusGeneration += 1
                    }
                }
                return
            }
            if renderState.tasks.isEmpty {
                if delta > 0 {
                    showAllFocused = true
                }
                return
            }
        }

        guard !renderState.tasks.isEmpty else { return }
        guard let selectedTaskID,
              let current = renderState.tasks.firstIndex(where: { $0.id == selectedTaskID })
        else {
            if delta > 0 {
                self.selectedTaskID = renderState.tasks[0].id
            }
            return
        }
        let updateSelection = {
            let next = current + delta
            if next < 0 {
                self.selectedTaskID = nil
                self.showAllFocused = false
                self.focusGeneration += 1
            } else if next >= self.renderState.tasks.count,
                      delta > 0,
                      self.renderState.showsAllHistory {
                self.selectedTaskID = nil
                self.showAllFocused = true
            } else {
                self.selectedTaskID = self.renderState.tasks[
                    min(next, self.renderState.tasks.count - 1)
                ].id
            }
        }
        updateSelection()
    }

    func back() {
        emit(["type": "return_to_launcher"])
    }

    func cancelSession() {
        guard !renderState.sessionID.isEmpty else { return }
        emit(["type": "cancel_session", "session_id": renderState.sessionID])
    }

    func openInTerminal() {
        guard !renderState.sessionID.isEmpty else { return }
        emit(["type": "open_in_terminal", "session_id": renderState.sessionID])
    }

    func toggleActionsMenuFromMouse() {
        toggleActionsMenu(selectingTopForKeyboard: false)
    }

    func toggleActionsMenuFromKeyboard() {
        toggleActionsMenu(selectingTopForKeyboard: true)
    }

    func toggleActionsMenu(selectingTopForKeyboard: Bool) {
        let opening = !showActionsMenu
        withAnimation(.easeOut(duration: 0.16)) {
            showActionsMenu = opening
            actionsMenuFocusIndex = opening && selectingTopForKeyboard ? 0 : nil
            actionsMenuFocusIsKeyboard = opening && selectingTopForKeyboard
        }
    }

    func focusActionsMenuItem(_ index: Int, fromKeyboard: Bool) {
        guard showActionsMenu, index >= 0, index < actionsMenuItemCount else { return }
        actionsMenuFocusIndex = index
        actionsMenuFocusIsKeyboard = fromKeyboard
    }

    func clearMouseActionsMenuFocus(_ index: Int) {
        guard showActionsMenu,
              !actionsMenuFocusIsKeyboard,
              actionsMenuFocusIndex == index
        else { return }
        actionsMenuFocusIndex = nil
    }

    func moveActionsMenuFocus(delta: Int, escapeToPromptAtTop: Bool) -> Bool {
        guard showActionsMenu, actionsMenuItemCount > 0 else { return false }
        let current: Int
        if let actionsMenuFocusIndex {
            current = actionsMenuFocusIndex
        } else {
            current = delta < 0 ? 0 : actionsMenuItemCount - 1
        }
        if escapeToPromptAtTop, delta < 0, current == 0 {
            _ = dismissActionsMenu()
            focusPrompt()
            return true
        }
        actionsMenuFocusIsKeyboard = true
        actionsMenuFocusIndex = (current + delta + actionsMenuItemCount) % actionsMenuItemCount
        return true
    }

    var actionsMenuItemCount: Int { 3 }

    func toggleShareWindowContext() {
        shareWindowContext.toggle()
    }

    func activateShareWindowContextShortcut() {
        focusActionsMenuItem(0, fromKeyboard: true)
        toggleShareWindowContext()
    }

    func toggleReadOnlyMode() {
        readOnlyMode.toggle()
    }

    func activateReadOnlyModeShortcut() {
        focusActionsMenuItem(1, fromKeyboard: true)
        toggleReadOnlyMode()
    }

    func expandAllHistory() {
        historyExpansionPending = true
        emit(["type": "expand_history"])
        showAllFocused = false
    }

    func loadHistorySelectingNext() {
        selectAfterHistoryCount = renderState.tasks.count
        expandAllHistory()
    }

    func noteScrollWheel() {
        scrollGeneration += 1
        let generation = scrollGeneration
        isScrolling = true
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.18) {
            guard self.scrollGeneration == generation else { return }
            self.isScrolling = false
        }
    }

    func dismissActionsMenu() -> Bool {
        guard showActionsMenu else { return false }
        withAnimation(.easeOut(duration: 0.12)) {
            showActionsMenu = false
            actionsMenuFocusIndex = nil
            actionsMenuFocusIsKeyboard = false
        }
        return true
    }

    func activateActionsMenu() -> Bool {
        guard showActionsMenu else { return false }
        switch actionsMenuFocusIndex ?? 0 {
        case 0:
            toggleShareWindowContext()
        case 1:
            toggleReadOnlyMode()
        case 2:
            openSettings()
        default:
            return false
        }
        return true
    }

    func openSettings() {
        showActionsMenu = false
        actionsMenuFocusIndex = nil
        actionsMenuFocusIsKeyboard = false
        emit(["type": "open_settings"])
    }

    func prepareForPresentation() {
        selectAfterHistoryCount = nil
        selectAfterHistoryID = nil
        historyExpansionPending = false
        renderState.showAll = false
        selectedTaskID = nil
        showAllFocused = false
        preserveScrollForNextSelection = false
        showActionsMenu = false
        actionsMenuFocusIndex = nil
        actionsMenuFocusIsKeyboard = false
        focusPrompt()
    }

    func focusPrompt() {
        focusGeneration += 1
    }

    func consumePreserveScrollForNextSelection() -> Bool {
        guard preserveScrollForNextSelection else { return false }
        preserveScrollForNextSelection = false
        return true
    }

    func expandHistory(selecting taskID: String) {
        historyExpansionPending = true
        selectAfterHistoryID = taskID
        emit(["type": "expand_history"])
        // Keep the current rows visible while AppKit expands the panel. The
        // selected task is applied when the paged rows arrive in commitSnapshot.
        showAllFocused = false
        preserveScrollForNextSelection = true
    }

    func emit(_ object: [String: Any]) {
        guard let callback,
              let data = try? JSONSerialization.data(withJSONObject: object)
        else { return }
        data.withUnsafeBytes { bytes in
            guard let base = bytes.baseAddress?.assumingMemoryBound(to: CChar.self) else { return }
            callback(base, data.count)
        }
    }
}

#if LAUNCHER_MODEL_TESTS
// Compiled only by the standalone model regression harness.
extension LauncherModel {
    static func runRegressionTests() {
        let model = LauncherModel()
        func snapshot(_ revision: Int, _ from: Int, _ epoch: Int, _ texts: [String]) -> Data {
            try! JSONSerialization.data(withJSONObject: [
                "revision": revision,
                "screen": ["Session": ["id": "test", "title": "Test", "status": "Completed",
                    "messages_from": from, "transcript_epoch": epoch,
                    "messages": texts.map { ["user": false, "text": $0] }]],
                "recent": [], "all": [], "history_total": 0,
            ])
        }
        func waitFor(_ revision: UInt64) {
            let deadline = Date().addingTimeInterval(5)
            while model.renderState.revision < revision && Date() < deadline {
                RunLoop.main.run(until: Date().addingTimeInterval(0.005))
            }
            precondition(model.renderState.revision == revision, "snapshot processing stalled")
        }
        model.applySnapshot(snapshot(1, 0, 0, ["question"]))
        waitFor(1)
        model.applySnapshot(snapshot(2, 1, 0, ["answer"]))
        waitFor(2)
        precondition(model.renderState.messages.map { $0.text } == ["question", "answer"])
        model.applySnapshot(snapshot(3, 1, 0, ["answer", "follow-up"]))
        waitFor(3)
        precondition(model.renderState.messages.count == 3, "overlapping delta duplicated messages")
        model.applySnapshot(snapshot(4, 3, 0, []))
        waitFor(4)
        precondition(model.renderState.messages.count == 3, "status update lost transcript")
        model.applySnapshot(snapshot(5, 0, 1, ["replacement"]))
        waitFor(5)
        precondition(model.renderState.messages.map { $0.text } == ["replacement"])
        let before = model.snapshotParseCount
        for revision in 6...105 {
            model.applySnapshot(snapshot(revision, 0, 1, ["latest \(revision)"]))
        }
        waitFor(105)
        precondition(model.snapshotParseCount - before <= 2, "snapshot burst was not coalesced")
        precondition(model.renderState.messages[0].text == "latest 105")

        let historyModel = LauncherModel()
        func launcherSnapshot(_ revision: Int, _ recent: [String], _ all: [String], _ total: Int) -> Data {
            func task(_ id: String) -> [String: Any] {
                ["id": id, "title": id, "preview": "", "status": "Completed", "unread": false]
            }
            return try! JSONSerialization.data(withJSONObject: [
                "revision": revision,
                "screen": "Launcher",
                "recent": recent.map(task),
                "all": all.map(task),
                "history_total": total,
            ])
        }
        func waitForHistory(_ revision: UInt64) {
            let deadline = Date().addingTimeInterval(5)
            while historyModel.renderState.revision < revision && Date() < deadline {
                RunLoop.main.run(until: Date().addingTimeInterval(0.005))
            }
            precondition(historyModel.renderState.revision == revision,
                         "history snapshot processing stalled")
        }
        historyModel.applySnapshot(launcherSnapshot(1, ["recent-1", "recent-2", "recent-3"], [], 95))
        waitForHistory(1)
        historyModel.expandAllHistory()
        precondition(!historyModel.renderState.showAll,
                     "history switched to an empty expanded list")
        historyModel.applySnapshot(launcherSnapshot(
            2,
            ["recent-1", "recent-2", "recent-3"],
            (1...50).map { "history-\($0)" },
            95
        ))
        waitForHistory(2)
        precondition(historyModel.renderState.showAll,
                     "history did not expand when paged rows arrived")
        precondition(historyModel.renderState.tasks.count == 50,
                     "expanded history did not expose the loaded page")
    }
}

func runLauncherModelRegressionTests() {
    LauncherModel.runRegressionTests()
}
#endif

