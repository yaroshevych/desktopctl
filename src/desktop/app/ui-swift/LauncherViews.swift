import AppKit
import Foundation
import SwiftUI
import UserNotifications

struct SessionBubbleTail: Shape {
    let pointsRight: Bool

    func path(in rect: CGRect) -> Path {
        var path = Path()

        if pointsRight {
            path.move(to: CGPoint(x: rect.minX, y: rect.minY))
            path.addLine(to: CGPoint(x: rect.minX, y: rect.maxY))
            path.addLine(to: CGPoint(x: rect.maxX, y: rect.maxY))
        } else {
            path.move(to: CGPoint(x: rect.maxX, y: rect.minY))
            path.addLine(to: CGPoint(x: rect.maxX, y: rect.maxY))
            path.addLine(to: CGPoint(x: rect.minX, y: rect.maxY))
        }

        path.closeSubpath()
        return path
    }
}

// SwiftUI's plain TextField draws its placeholder with the NSTextFieldCell but
// typed text with the field editor (an NSTextView). The two use different line
// metrics, so text visibly jumps a couple of points when the field gains focus.
// Building the field ourselves with a single-line cell makes both draw
// identically, eliminating the jump.
final class AppKitPromptTextField: NSTextField {
    var onCommandReturn: (() -> Void)?

    override func keyDown(with event: NSEvent) {
        let modifiers = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let isCommandReturn = (event.keyCode == 36 || event.keyCode == 76) && modifiers == .command
        guard isCommandReturn else {
            super.keyDown(with: event)
            return
        }
        onCommandReturn?()
    }
}

struct AppKitPromptField: NSViewRepresentable {
    let placeholder: String
    @Binding var text: String
    var isFocused: FocusState<Bool>.Binding
    let onSubmit: () -> Void
    let onCommandReturn: (() -> Void)?

    init(
        placeholder: String,
        text: Binding<String>,
        isFocused: FocusState<Bool>.Binding,
        onSubmit: @escaping () -> Void,
        onCommandReturn: (() -> Void)? = nil
    ) {
        self.placeholder = placeholder
        self._text = text
        self.isFocused = isFocused
        self.onSubmit = onSubmit
        self.onCommandReturn = onCommandReturn
    }

    func makeCoordinator() -> Coordinator {
        Coordinator()
    }

    func makeNSView(context: Context) -> AppKitPromptTextField {
        let field = AppKitPromptTextField()
        field.onCommandReturn = onCommandReturn
        field.placeholderString = placeholder
        let systemFont = NSFont.systemFont(ofSize: 20, weight: .regular)
        if let descriptor = systemFont.fontDescriptor.withDesign(.rounded),
           let roundedFont = NSFont(descriptor: descriptor, size: 20) {
            field.font = roundedFont
        } else {
            field.font = systemFont
        }
        field.isBezeled = false
        field.isBordered = false
        field.drawsBackground = false
        field.isEditable = true
        field.isSelectable = true
        field.focusRingType = .none
        field.alignment = .natural
        field.cell?.usesSingleLineMode = true
        field.cell?.isScrollable = true
        field.cell?.wraps = false
        field.delegate = context.coordinator
        field.target = context.coordinator
        field.action = #selector(Coordinator.textChanged(_:))
        field.setAccessibilityLabel("Follow-up prompt")
        return field
    }

    func updateNSView(_ field: AppKitPromptTextField, context: Context) {
        let coordinator = context.coordinator
        coordinator.parent = self
        field.onCommandReturn = onCommandReturn

        if field.stringValue != text {
            field.stringValue = text
        }

        // Focus was requested (e.g. session opened) but hasn't landed yet:
        // keep asking until the field is in a window and becomes first
        // responder. Real focus changes are reported via the delegate.
        if isFocused.wrappedValue, field.currentEditor() == nil {
            attemptFocus(field)
        }
    }

    func attemptFocus(_ field: NSTextField) {
        DispatchQueue.main.async { [weak field] in
            guard let field else { return }
            if field.window != nil {
                field.window?.makeFirstResponder(field)
            } else if let coordinator = field.delegate as? Coordinator, coordinator.parent != nil {
                attemptFocus(field)
            }
        }
    }

    final class Coordinator: NSObject, NSTextFieldDelegate {
        var parent: AppKitPromptField?

        @objc func textChanged(_ sender: NSTextField) {
            parent?.text = sender.stringValue
            if sender.currentEditor() != nil {
                parent?.onSubmit()
            }
        }

        func control(
            _ control: NSControl,
            textView: NSTextView,
            doCommandBy commandSelector: Selector
        ) -> Bool {
            guard commandSelector == #selector(NSResponder.insertNewline(_:)) else {
                return false
            }
            guard !textView.hasMarkedText() else {
                return false
            }

            guard let event = NSApp.currentEvent else {
                parent?.onSubmit()
                return true
            }
            let modifiers = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            let nonCommandModifiers = modifiers.subtracting([.command, .numericPad])
            guard nonCommandModifiers.isEmpty else {
                return false
            }

            if modifiers.contains(.command) {
                parent?.onCommandReturn?()
            } else {
                parent?.text = control.stringValue
                parent?.onSubmit()
            }
            return true
        }

        func controlTextDidBeginEditing(_ obj: Notification) {
            guard let parent else { return }
            if !parent.isFocused.wrappedValue {
                parent.isFocused.wrappedValue = true
            }
        }

        func controlTextDidChange(_ obj: Notification) {
            guard let field = obj.object as? NSTextField else { return }
            parent?.text = field.stringValue
        }

        func controlTextDidEndEditing(_ obj: Notification) {
            guard let parent else { return }
            if parent.isFocused.wrappedValue {
                parent.isFocused.wrappedValue = false
            }
        }
    }
}

struct LauncherRootView: View {
    @ObservedObject var model: LauncherModel
    @FocusState var promptFocused: Bool
    @State var hoveredTaskID: String?
    @State var showAllHovered = false
    @Environment(\.colorScheme) var colorScheme
    @Environment(\.accessibilityReduceTransparency) var reduceTransparency

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if model.renderState.screen == "Session" {
                sessionBody
                    .padding(.leading, LauncherTheme.Spacing.lg)
                    .padding(.trailing, LauncherTheme.Spacing.md)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            } else {
                launcherBody
            }
        }
        .background {
            ZStack {
                LauncherVisualEffectView()
                LauncherTheme.panelScrim(
                    colorScheme: colorScheme,
                    reduceTransparency: reduceTransparency
                )
            }
        }
        .clipShape(
            RoundedRectangle(
                cornerRadius: LauncherTheme.Radius.panel,
                style: .continuous
            )
        )
        // Keep the transparent pixels in the rounded corners attached to the
        // panel for hit testing. Without this, clicks there reach the window
        // behind the borderless panel.
        .contentShape(Rectangle())
        // Keep native resize handles inside the panel's input region even
        // though the visual surface has rounded corners.
        .overlay(alignment: .bottomLeading) {
            Rectangle()
                .fill(Color.black.opacity(0.001))
                .frame(width: 32, height: 32)
                .contentShape(Rectangle())
        }
        .overlay(alignment: .bottomTrailing) {
            Rectangle()
                .fill(Color.black.opacity(0.001))
                .frame(width: 32, height: 32)
                .contentShape(Rectangle())
        }
        .overlay {
            RoundedRectangle(
                cornerRadius: LauncherTheme.Radius.panel,
                style: .continuous
            )
            .strokeBorder(
                LauncherTheme.panelEdge(colorScheme: colorScheme),
                lineWidth: 0.5
            )
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .onAppear {
            DispatchQueue.main.async { promptFocused = true }
        }
        .onChange(of: model.renderState.screen) { screen in
            guard screen == "Session", model.renderState.sessionStatus != "Running" else {
                return
            }
            DispatchQueue.main.async {
                promptFocused = true
            }
        }
        .onChange(of: model.renderState.sessionStatus) { status in
            guard model.renderState.screen == "Session", status != "Running" else {
                return
            }
            DispatchQueue.main.async {
                promptFocused = true
            }
        }
        .onChange(of: model.focusGeneration) { _ in
            promptFocused = false
            DispatchQueue.main.async {
                promptFocused = true
            }
        }
        .onChange(of: model.showActionsMenu) { visible in
            if visible {
                promptFocused = false
            } else {
                DispatchQueue.main.async { promptFocused = true }
            }
        }
        .onChange(of: model.isScrolling) { scrolling in
            if scrolling {
                hoveredTaskID = nil
                showAllHovered = false
            }
        }
    }

    @ViewBuilder
    var launcherBody: some View {
        HStack(spacing: LauncherTheme.Spacing.sm) {
            TextField("Ask DesktopCtl…", text: $model.prompt)
                .textFieldStyle(.plain)
                .font(.system(size: 20, weight: .regular, design: .rounded))
                .focused($promptFocused)
                .onSubmit { model.sendPrompt() }
                .accessibilityLabel("Launcher prompt")
            actionsButton
        }
        .frame(height: 50)
        .padding(.leading, LauncherTheme.Spacing.xxl)
        .padding(.trailing, LauncherTheme.Spacing.md)
        .overlay(alignment: .bottom) {
            if !model.renderState.tasks.isEmpty || model.renderState.showsAllHistory {
                Rectangle()
                    .fill(LauncherTheme.textTertiary.opacity(0.24))
                    .frame(height: 0.5)
            }
        }

        if !model.renderState.tasks.isEmpty || model.renderState.showsAllHistory {
            ScrollViewReader { proxy in
                ScrollView(.vertical, showsIndicators: false) {
                    ZStack(alignment: .topLeading) {
                        LazyVStack(alignment: .leading, spacing: 2) {
                            ForEach(model.renderState.tasks) { task in
                                Button(action: { model.open(task) }) {
                                    taskRow(task)
                                }
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .frame(height: 42)
                                .buttonStyle(.plain)
                                .onHover { hovered in
                                    hoveredTaskID = !model.isScrolling && hovered ? task.id : nil
                                }
                                .background {
                                    if model.selectedTaskID == task.id || hoveredTaskID == task.id {
                                        rowHighlight(isSelected: model.selectedTaskID == task.id)
                                    }
                                }
                                .transition(.opacity.combined(with: .move(edge: .top)))
                                .id(task.id)
                                .accessibilityLabel(
                                    statusLabel(task.status).isEmpty
                                        ? task.title
                                        : "\(task.title), \(statusLabel(task.status))"
                                )
                                .accessibilityHint("Open task")
                            }
                            if model.renderState.showsAllHistory {
                                Button(action: model.expandAllHistory) {
                                    showAllRow
                                }
                                .buttonStyle(.plain)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .frame(height: 42, alignment: .topLeading)
                                .foregroundStyle(LauncherTheme.textSecondary)
                                .background {
                                    if model.showAllFocused || showAllHovered {
                                        rowHighlight(isSelected: model.showAllFocused)
                                    }
                                }
                                .onHover { hovered in
                                    showAllHovered = !model.isScrolling && hovered
                                }
                                .transition(.identity)
                                .accessibilityHint("Expand session history")
                            }
                        }
                        .padding(.horizontal, LauncherTheme.Spacing.md)
                        .padding(.top, LauncherTheme.Spacing.md)
                    }
                }
                .onChange(of: model.selectedTaskID) { selected in
                    hoveredTaskID = nil
                    if model.consumePreserveScrollForNextSelection() {
                        return
                    }
                    if let selected {
                        proxy.scrollTo(selected, anchor: .center)
                    }
                }
            }
        }

    }

    @ViewBuilder
    func rowHighlight(isSelected: Bool) -> some View {
        RoundedRectangle(
            cornerRadius: LauncherTheme.Radius.row,
            style: .continuous
        )
        .fill(
            isSelected
                ? LauncherTheme.selection(
                    colorScheme: colorScheme,
                    reduceTransparency: reduceTransparency
                )
                : LauncherTheme.hover(
                    colorScheme: colorScheme,
                    reduceTransparency: reduceTransparency
                )
        )
    }

    var showAllRow: some View {
        HStack(alignment: .top, spacing: 9) {
            Image(systemName: "chevron.down")
                .font(.system(size: 10, weight: .semibold))
                .foregroundColor(.secondary)
                .frame(width: 10, height: 18)
            VStack(alignment: .leading, spacing: 2) {
                Text(model.renderState.showAll ? "Show more" : "Show history")
                    .font(.body)
                Text("\(model.renderState.additionalTaskCount) more sessions")
                    .font(.caption)
                    .foregroundColor(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
    }

    var actionsButton: some View {
        optionsButton(
            title: model.renderState.activeApp ?? "Agent Context",
            accessibilityHint: "Open launcher options"
        )
    }

    var sessionActionsButton: some View {
        optionsButton(
            title: model.renderState.activeApp ?? "Agent Context",
            accessibilityHint: "Open session options"
        )
    }

    func optionsButton(title: String, accessibilityHint: String) -> some View {
        LauncherPillButton(action: model.toggleActionsMenuFromMouse) {
            HStack(spacing: LauncherTheme.Spacing.md) {
                Image(systemName: "macwindow.badge.plus")
                    .font(.system(size: 12, weight: .regular))
                    .accessibilityHidden(true)
                Text(title)
                    .font(.system(size: 13, weight: .regular))
                    .foregroundStyle(LauncherTheme.textSecondary)
                    .lineLimit(1)
                if model.renderState.renderKeyboardShortcuts {
                    HStack(spacing: 2) {
                        LauncherKeyCap(title: "⌘")
                        LauncherKeyCap(title: "K")
                    }
                }
            }
        }
        .accessibilityLabel(title)
        .accessibilityHint(accessibilityHint)
        .background {
            LauncherActionMenuAnchor(model: model)
        }
    }

    @ViewBuilder
    var sessionBody: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                LauncherPillButton(action: model.back) {
                    HStack(spacing: LauncherTheme.Spacing.md) {
                        Image(systemName: "chevron.left")
                            .font(.system(size: 13, weight: .regular))
                        Text("Sessions")
                            .font(.system(size: 13, weight: .regular))
                            .foregroundStyle(LauncherTheme.textSecondary)
                        if model.renderState.renderKeyboardShortcuts {
                            LauncherKeyCap(title: "Esc", horizontalPadding: 3)
                        }
                    }
                    .foregroundStyle(LauncherTheme.textSecondary)
                }
                    .accessibilityLabel("Back to sessions")
                Spacer()
                if model.renderState.terminalAvailable {
                    LauncherPillButton(action: model.openInTerminal) {
                        HStack(spacing: LauncherTheme.Spacing.md) {
                            Text("Continue in \(model.renderState.continueLabel)")
                                .font(.system(size: 13, weight: .regular))
                                .foregroundStyle(LauncherTheme.textSecondary)
                            if model.renderState.renderKeyboardShortcuts {
                                HStack(spacing: 2) {
                                    LauncherKeyCap(title: "⌘")
                                    LauncherKeyCap(title: "↵")
                                }
                            }
                        }
                        .foregroundStyle(LauncherTheme.textSecondary)
                    }
                    .keyboardShortcut(.return, modifiers: .command)
                    .accessibilityHint("Continue this session in \(model.renderState.continueLabel)")
                }
            }
            .frame(height: 50)

            Rectangle()
                .fill(LauncherTheme.textTertiary.opacity(0.24))
                .frame(height: 0.5)
                .frame(maxWidth: .infinity)
                .padding(.horizontal, -LauncherTheme.Spacing.lg)
                .padding(.top, LauncherTheme.Spacing.md)

            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 12) {
                        ForEach(Array(model.renderState.messages.enumerated()), id: \.offset) { index, message in
                            let bubbleColor = message.user
                                ? Color(nsColor: .systemBlue)
                                : Color.primary
                            let bubbleOpacity = message.user ? 1.0 : 0.10
                            HStack {
                                if message.user { Spacer(minLength: 42) }
                                Text(message.text)
                                    .textSelection(.enabled)
                                    .frame(
                                        maxWidth: message.text.count > 180 ? 560 : nil,
                                        alignment: .leading
                                    )
                                    .fixedSize(horizontal: false, vertical: true)
                                    .padding(.horizontal, 13)
                                    .padding(.vertical, 9)
                                    .foregroundColor(message.user ? .white : .primary)
                                    .background {
                                        ZStack(alignment: message.user ? .bottomTrailing : .bottomLeading) {
                                            RoundedRectangle(cornerRadius: 17, style: .continuous)
                                                .fill(bubbleColor)
                                            SessionBubbleTail(pointsRight: message.user)
                                                .fill(bubbleColor)
                                                .frame(width: 25, height: 14)
                                                .offset(x: message.user ? 3 : -3, y: 0)
                                        }
                                        .compositingGroup()
                                        .opacity(bubbleOpacity)
                                    }
                                if !message.user { Spacer(minLength: 42) }
                            }
                            .frame(maxWidth: .infinity, alignment: message.user ? .trailing : .leading)
                            .padding(.leading, message.user ? 0 : LauncherTheme.Spacing.xs)
                            .padding(.trailing, message.user ? LauncherTheme.Spacing.xs : 0)
                            .id(index)
                            .accessibilityElement(children: .combine)
                            .accessibilityLabel("\(message.user ? "You" : model.renderState.continueLabel): \(message.text)")
                        }
                        if model.renderState.sessionStatus == "Running" {
                            let workingBubbleColor = Color.primary
                            HStack {
                                HStack(spacing: 8) {
                                    ProgressView()
                                        .controlSize(.small)
                                    Text("\(model.renderState.continueLabel) is working…")
                                        .foregroundColor(.primary)
                                }
                                .padding(.horizontal, 13)
                                .padding(.vertical, 9)
                                .background {
                                    ZStack(alignment: .bottomLeading) {
                                        RoundedRectangle(cornerRadius: 17, style: .continuous)
                                            .fill(workingBubbleColor)
                                        SessionBubbleTail(pointsRight: false)
                                            .fill(workingBubbleColor)
                                            .frame(width: 25, height: 14)
                                            .offset(x: -3, y: 0)
                                        }
                                        .compositingGroup()
                                        .opacity(0.10)
                                }
                                Spacer(minLength: 42)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.leading, LauncherTheme.Spacing.xs)
                            .id("working")
                            .accessibilityElement(children: .combine)
                            .accessibilityLabel("Pi is working")
                        }
                        ForEach(Array(model.displayedQueuedFollowUps.enumerated()), id: \.offset) { index, message in
                            HStack {
                                Spacer(minLength: 42)
                                Text(message)
                                    .textSelection(.enabled)
                                    .frame(
                                        maxWidth: message.count > 180 ? 560 : nil,
                                        alignment: .leading
                                    )
                                    .fixedSize(horizontal: false, vertical: true)
                                    .padding(.horizontal, 13)
                                    .padding(.vertical, 9)
                                    .foregroundColor(.white)
                                    .background {
                                        ZStack(alignment: .bottomTrailing) {
                                            RoundedRectangle(cornerRadius: 17, style: .continuous)
                                                .fill(Color(nsColor: .systemBlue))
                                            if index == model.displayedQueuedFollowUps.count - 1 {
                                                SessionBubbleTail(pointsRight: true)
                                                    .fill(Color(nsColor: .systemBlue))
                                                    .frame(width: 25, height: 14)
                                                    .offset(x: 3, y: 0)
                                            }
                                        }
                                        .compositingGroup()
                                    }
                            }
                            .frame(maxWidth: .infinity, alignment: .trailing)
                            .padding(.trailing, LauncherTheme.Spacing.xs)
                            .id("queued-\(index)")
                            .accessibilityElement(children: .combine)
                            .accessibilityLabel("You: \(message)")
                        }
                    }
                    .padding(.top, 4)
                    .padding(.bottom, 8)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .onAppear {
                    if let last = model.displayedQueuedFollowUps.indices.last {
                        DispatchQueue.main.async {
                            proxy.scrollTo("queued-\(last)", anchor: .bottom)
                        }
                        return
                    }
                    if model.renderState.sessionStatus == "Running" {
                        DispatchQueue.main.async {
                            proxy.scrollTo("working", anchor: .bottom)
                        }
                        return
                    }
                    guard let last = model.renderState.messages.indices.last else { return }
                    DispatchQueue.main.async {
                        proxy.scrollTo(last, anchor: .bottom)
                    }
                }
                .onChange(of: model.renderState.messages.count) { _ in
                    if let last = model.displayedQueuedFollowUps.indices.last {
                        DispatchQueue.main.async {
                            proxy.scrollTo("queued-\(last)", anchor: .bottom)
                        }
                        return
                    }
                    guard let last = model.renderState.messages.indices.last else { return }
                    DispatchQueue.main.async {
                        proxy.scrollTo(last, anchor: .bottom)
                    }
                }
                .onChange(of: model.displayedQueuedFollowUps.count) { _ in
                    guard let last = model.displayedQueuedFollowUps.indices.last else { return }
                    DispatchQueue.main.async {
                        proxy.scrollTo("queued-\(last)", anchor: .bottom)
                    }
                }
                .onChange(of: model.renderState.sessionStatus) { status in
                    if status == "Completed" || status == "Failed" || status == "Cancelled" {
                        model.flushQueuedFollowUps()
                        return
                    }
                    if status == "Running" {
                        DispatchQueue.main.async {
                            proxy.scrollTo("working", anchor: .bottom)
                        }
                    }
                }
            }

            Rectangle()
                .fill(LauncherTheme.textTertiary.opacity(0.24))
                .frame(height: 0.5)
                .frame(maxWidth: .infinity)
                .padding(.horizontal, -LauncherTheme.Spacing.lg)

            HStack(spacing: 8) {
                AppKitPromptField(
                    placeholder: "Follow up…",
                    text: $model.prompt,
                    isFocused: $promptFocused,
                    onSubmit: { model.sendPrompt() },
                    onCommandReturn: model.openInTerminal
                )
                .frame(maxWidth: .infinity)
                .frame(height: LauncherTheme.controlHeight)
                if model.renderState.sessionStatus == "Running" {
                    Spacer()
                    LauncherBarButton(title: "Stop", systemImage: "stop.fill", action: model.cancelSession)
                        .keyboardShortcut(.cancelAction)
                        .accessibilityHint("Cancel running session")
                }
                sessionActionsButton
            }
            .frame(maxWidth: .infinity)
            .frame(height: 50)
            .padding(.leading, 4)
        }
    }

    func taskRow(_ task: LauncherTask) -> some View {
        HStack(alignment: .top, spacing: 9) {
            Image(systemName: task.unread ? "circle.fill" : "circle")
                .font(.system(size: 7))
                .foregroundColor(task.unread ? .accentColor : .secondary)
                .frame(width: 10, height: 18)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(task.title)
                        .font(.body)
                        .lineLimit(1)
                    if !statusLabel(task.status).isEmpty {
                        Text(statusLabel(task.status))
                            .font(.caption2)
                            .foregroundColor(.secondary)
                    }
                }
                if !task.preview.isEmpty {
                    Text(task.preview)
                        .font(.caption)
                        .foregroundColor(.secondary)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
    }

    func statusLabel(_ value: String) -> String {
        switch value {
        case "Running": return "Working"
        case "Completed": return ""
        case "Failed": return "Failed"
        case "Cancelled": return "Cancelled"
        default: return value
        }
    }
}

struct LauncherActionsMenu: View {
    @ObservedObject var model: LauncherModel
    @Environment(\.colorScheme) var colorScheme
    @Environment(\.accessibilityReduceTransparency) var reduceTransparency

    var body: some View {
        VStack(spacing: 0) {
            LauncherActionsMenuRow(
                model: model,
                index: 0,
                title: "Share window context",
                systemImage: model.shareWindowContext ? "checkmark.square.fill" : "square",
                showsIcon: true,
                systemImageColor: model.shareWindowContext
                    ? LauncherTheme.textSecondary
                    : LauncherTheme.textTertiary,
                accessibilityValue: model.shareWindowContext ? "On" : "Off",
                keyboardShortcut: model.renderState.renderKeyboardShortcuts ? ["S"] : nil,
                secondaryKeyboardShortcut: nil,
                action: model.toggleShareWindowContext
            )

            LauncherActionsMenuRow(
                model: model,
                index: 1,
                title: "Read-only mode",
                systemImage: model.readOnlyMode ? "checkmark.square.fill" : "square",
                showsIcon: true,
                systemImageColor: model.readOnlyMode
                    ? LauncherTheme.textSecondary
                    : LauncherTheme.textTertiary,
                accessibilityValue: model.readOnlyMode ? "On" : "Off",
                keyboardShortcut: model.renderState.renderKeyboardShortcuts ? ["R"] : nil,
                secondaryKeyboardShortcut: nil,
                action: model.toggleReadOnlyMode
            )

            LauncherActionsMenuRow(
                model: model,
                index: 2,
                title: "Settings",
                systemImage: "gearshape",
                showsIcon: false,
                systemImageColor: LauncherTheme.textSecondary,
                accessibilityValue: "",
                keyboardShortcut: model.renderState.renderKeyboardShortcuts ? ["⌘", ","] : nil,
                secondaryKeyboardShortcut: nil,
                action: { _ = model.activateActionsMenu() }
            )
        }
        .padding(4)
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(Color(nsColor: .windowBackgroundColor))
        )
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(LauncherTheme.panelEdge(colorScheme: colorScheme), lineWidth: 0.5)
        )
        .shadow(color: .black.opacity(0.24), radius: 12, y: 5)
        .frame(width: 246, height: 128)
    }
}

struct LauncherActionsMenuRow: View {
    @ObservedObject var model: LauncherModel
    let index: Int
    let title: String
    let systemImage: String
    let showsIcon: Bool
    let systemImageColor: Color
    let accessibilityValue: String
    let keyboardShortcut: [String]?
    let secondaryKeyboardShortcut: [String]?
    let action: () -> Void

    @Environment(\.colorScheme) var colorScheme
    @Environment(\.accessibilityReduceTransparency) var reduceTransparency
    @State var isHovered = false

    var body: some View {
        Button(action: {
            model.focusActionsMenuItem(index, fromKeyboard: false)
            action()
        }) {
            HStack(spacing: LauncherTheme.Spacing.lg) {
                if showsIcon {
                    Image(systemName: systemImage)
                        .foregroundStyle(systemImageColor)
                        .frame(width: 18)
                        .accessibilityHidden(true)
                } else {
                    Color.clear
                        .frame(width: 18)
                        .accessibilityHidden(true)
                }
                VStack(alignment: .leading, spacing: 1) {
                    HStack(spacing: LauncherTheme.Spacing.sm) {
                        Text(title)
                            .font(.system(size: 13, weight: .regular))
                            .foregroundStyle(LauncherTheme.textSecondary)
                            .lineLimit(1)
                            .layoutPriority(1)
                        Spacer(minLength: LauncherTheme.Spacing.sm)
                        if let keyboardShortcut {
                            HStack(spacing: 2) {
                                ForEach(keyboardShortcut, id: \.self) { key in
                                    LauncherKeyCap(title: key)
                                }
                            }
                        }
                    }
                    if let secondaryKeyboardShortcut {
                        HStack(spacing: 2) {
                            Spacer(minLength: 0)
                            ForEach(secondaryKeyboardShortcut, id: \.self) { key in
                                LauncherKeyCap(title: key)
                            }
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, LauncherTheme.Spacing.xl)
            .frame(width: 238, height: 38)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .background(rowBackground)
        .onHover { hovered in
            isHovered = hovered
            if hovered {
                model.focusActionsMenuItem(index, fromKeyboard: false)
            } else {
                model.clearMouseActionsMenuFocus(index)
            }
        }
        .accessibilityLabel(title)
        .accessibilityValue(accessibilityValue)
    }

    var rowBackground: some View {
        RoundedRectangle(cornerRadius: 7, style: .continuous)
            .fill(
                model.actionsMenuFocusIsKeyboard
                    ? model.actionsMenuFocusIndex == index
                        ? LauncherTheme.selection(
                            colorScheme: colorScheme,
                            reduceTransparency: reduceTransparency
                        )
                        : Color.clear
                    : isHovered
                        ? LauncherTheme.hover(
                            colorScheme: colorScheme,
                            reduceTransparency: reduceTransparency
                        )
                        : model.actionsMenuFocusIndex == index
                            ? LauncherTheme.selection(
                                colorScheme: colorScheme,
                                reduceTransparency: reduceTransparency
                            )
                            : Color.clear
            )
    }

}

var model: LauncherModel?
var hosting: NSHostingView<LauncherRootView>?
var actionMenuPanel: NSPanel?
weak var actionMenuParent: NSWindow?
var scrollWheelMonitor: Any?
var actionMenuEventMonitor: Any?
var actionMenuKeyEventMonitor: Any?
var actionMenuActivationObserver: NSObjectProtocol?
var launcherSettingsObserver: NSObjectProtocol?

let launcherActionsMenuSize = NSSize(width: 246, height: 128)

