import SwiftUI

/// The three-column workspace: tab strip on top, collapsible and resizable side
/// columns, and the active tab's page in the middle.
///
/// Compact widths keep the tab strip and the centre page and move both side
/// columns into a drawer and a sheet.
struct WorkspaceShellView: View {
    let store: AppStore
    let l10n: LocalizationManager
    let workspace: WorkspaceStore
    var onRequestImport: () -> Void
    var onOpenSync: () -> Void
    var onRequestExport: (PDFExportContext) -> Void
    var onOpenGroupManager: () -> Void

    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @State private var resizeStartWidth: CGFloat?

    private var isRegular: Bool { horizontalSizeClass == .regular }

    var body: some View {
        VStack(spacing: 0) {
            topBar

            HStack(spacing: 0) {
                if isRegular && workspace.leftOpen {
                    WorkspaceSidebarView(
                        store: store,
                        l10n: l10n,
                        workspace: workspace,
                        onRequestImport: onRequestImport,
                        onOpenSync: onOpenSync,
                        onOpenGroupManager: onOpenGroupManager,
                        onNavigate: nil
                    )
                    .frame(width: workspace.leftWidth)
                    .background(ReinforceTheme.canvas)

                    resizeHandle(side: .left)
                }

                centerColumn
                    .frame(maxWidth: .infinity, maxHeight: .infinity)

                if isRegular && workspace.rightOpen && workspace.canShowContextPane {
                    resizeHandle(side: .right)

                    contextPane
                        .frame(width: workspace.rightWidth)
                        .background(ReinforceTheme.canvas)
                }
            }
            .frame(maxHeight: .infinity)
        }
        .background(ReinforceTheme.canvas)
        .overlay(alignment: .leading) {
            if !isRegular && workspace.mobileLeftOpen {
                drawer
            }
        }
        .animation(.easeInOut(duration: 0.2), value: workspace.mobileLeftOpen)
        .sheet(isPresented: Binding(
            get: { !isRegular && workspace.mobileRightOpen },
            set: { workspace.mobileRightOpen = $0 }
        )) {
            compactContextSheet
        }
    }

    // MARK: - Top bar

    private var topBar: some View {
        HStack(spacing: 8) {
            if !isRegular {
                iconButton("line.3.horizontal", label: l10n.t("workspace.sidebar.toggleLeft")) {
                    workspace.mobileLeftOpen = true
                }
                .accessibilityIdentifier("workspace-open-sidebar")
            } else {
                iconButton(
                    "sidebar.leading",
                    label: l10n.t("workspace.sidebar.toggleLeft"),
                    active: workspace.leftOpen
                ) {
                    workspace.toggleLeft()
                }
                .accessibilityIdentifier("workspace-toggle-left")

                Text(l10n.t("app.name"))
                    .font(.headline)
                    .foregroundStyle(ReinforceTheme.ink)
                    .padding(.trailing, 4)
            }

            tabStrip

            if isRegular {
                iconButton(
                    "sidebar.trailing",
                    label: l10n.t("workspace.sidebar.toggleRight"),
                    active: workspace.rightOpen && workspace.canShowContextPane
                ) {
                    workspace.toggleRight()
                }
                .disabled(!workspace.canShowContextPane)
                .opacity(workspace.canShowContextPane ? 1 : 0.35)
                .accessibilityIdentifier("workspace-toggle-right")
            } else if workspace.canShowContextPane {
                iconButton("sidebar.trailing", label: l10n.t("workspace.sidebar.context")) {
                    workspace.mobileRightOpen = true
                }
                .accessibilityIdentifier("workspace-open-context")
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(ReinforceTheme.surface)
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(ReinforceTheme.border)
                .frame(height: 1)
        }
    }

    private var tabStrip: some View {
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 4) {
                    ForEach(workspace.tabs) { tab in
                        tabChip(tab)
                            .id(tab.id)
                    }

                    Menu {
                        Button {
                            workspace.openHome()
                        } label: {
                            Label(l10n.t("workspace.tabs.home"), systemImage: "book.closed")
                        }
                        Button {
                            workspace.openStudy()
                        } label: {
                            Label(l10n.t("workspace.tabs.study"), systemImage: "checklist")
                        }
                        Button {
                            workspace.openPractical()
                        } label: {
                            Label(l10n.t("workspace.tabs.practical"), systemImage: "timer")
                        }
                    } label: {
                        Image(systemName: "plus")
                            .font(.caption.weight(.bold))
                            .foregroundStyle(ReinforceTheme.inkMuted)
                            .frame(width: 30, height: 30)
                    }
                    .accessibilityLabel(l10n.t("workspace.tabs.new"))
                }
                .padding(.vertical, 2)
            }
            .accessibilityIdentifier("workspace-tabs")
            .onChange(of: workspace.activeTabId) { _, id in
                withAnimation(.easeInOut(duration: 0.2)) {
                    proxy.scrollTo(id, anchor: .center)
                }
            }
        }
    }

    private func tabChip(_ tab: WorkspaceTab) -> some View {
        let active = tab.id == workspace.activeTabId
        return HStack(spacing: 4) {
            Button {
                workspace.activate(tab.id)
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: tab.kind.iconName)
                        .font(.caption2)
                    Text(tab.displayTitle(l10n))
                        .font(.subheadline)
                        .lineLimit(1)
                }
                .foregroundStyle(active ? ReinforceTheme.accent : ReinforceTheme.inkMuted)
                .padding(.leading, 10)
                .padding(.trailing, 4)
                .frame(height: 30)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("workspace-tab-\(tab.id)")

            Button {
                workspace.close(tab.id)
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 9, weight: .bold))
                    .foregroundStyle(active ? ReinforceTheme.accent : ReinforceTheme.inkMuted)
                    .frame(width: 22, height: 30)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(l10n.t("workspace.tabs.closeTab"))
        }
        .background(active ? ReinforceTheme.accentSoft : Color.clear)
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .stroke(active ? ReinforceTheme.accent.opacity(0.4) : Color.clear, lineWidth: 1)
        )
    }

    private func iconButton(
        _ systemName: String,
        label: String,
        active: Bool = false,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.body)
                .foregroundStyle(active ? ReinforceTheme.accent : ReinforceTheme.inkMuted)
                .frame(width: 32, height: 32)
                .background(active ? ReinforceTheme.accentSoft : Color.clear)
                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }

    // MARK: - Center

    @ViewBuilder
    private var centerColumn: some View {
        if let tab = workspace.activeTab {
            tabContent(tab)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(ReinforceTheme.canvas)
        } else {
            Text(l10n.t("common.empty"))
                .font(.subheadline)
                .foregroundStyle(ReinforceTheme.inkMuted)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    @ViewBuilder
    private func tabContent(_ tab: WorkspaceTab) -> some View {
        switch tab.kind {
        case .home:
            ReadingHomeView(
                store: store,
                l10n: l10n,
                onRequestImport: onRequestImport,
                onOpenSyncSheet: onOpenSync,
                onRequestExport: onRequestExport,
                onOpenNote: { workspace.openNote($0) },
                onOpenCard: { workspace.openCard(id: $0) },
                onOpenQuestion: { workspace.openQuestion(id: $0) }
            )
        case .note:
            if let model = tab.note {
                NoteReadingView(
                    model: model,
                    store: store,
                    l10n: l10n,
                    onOpenCard: { workspace.openCard(id: $0) },
                    onRequestExport: onRequestExport
                )
            } else {
                Text(l10n.t("common.empty"))
            }
        case .card:
            if let cardId = tab.resourceId {
                KnowledgeCardDetailView(
                    cardId: cardId,
                    store: store,
                    l10n: l10n,
                    onOpenCard: { workspace.openCard(id: $0) }
                )
            }
        case .question:
            if let questionId = tab.resourceId {
                QuestionCardDetailView(
                    questionId: questionId,
                    store: store,
                    l10n: l10n,
                    onOpenCard: { workspace.openCard(id: $0) }
                )
            }
        case .study:
            StudyHubView(
                store: store,
                l10n: l10n,
                defaultMode: .dailyDue,
                onRequestExport: onRequestExport,
                onOpenGroupManager: onOpenGroupManager
            )
        case .practical:
            StudyHubView(
                store: store,
                l10n: l10n,
                defaultMode: .practicalExam,
                onRequestExport: onRequestExport,
                onOpenGroupManager: onOpenGroupManager
            )
        case .session:
            if let quiz = tab.quiz {
                QuizWorkspaceView(
                    viewModel: quiz,
                    store: store,
                    l10n: l10n,
                    onClose: { workspace.close(tab.id) }
                )
            }
        }
    }

    // MARK: - Context pane

    @ViewBuilder
    private var contextPane: some View {
        if let tab = workspace.activeTab {
            switch tab.contextPane {
            case .noteOutline:
                if let model = tab.note {
                    NoteOutlineSidebarView(model: model, l10n: l10n)
                }
            case .questions:
                if let quiz = tab.quiz {
                    QuizQuestionSidebarView(viewModel: quiz, l10n: l10n)
                }
            case .none:
                EmptyView()
            }
        }
    }

    @ViewBuilder
    private var compactContextPane: some View {
        if let tab = workspace.activeTab {
            switch tab.contextPane {
            case .noteOutline:
                if let model = tab.note {
                    NoteOutlineSidebarView(model: model, l10n: l10n) {
                        workspace.mobileRightOpen = false
                    }
                }
            case .questions:
                if let quiz = tab.quiz {
                    QuizQuestionSidebarView(viewModel: quiz, l10n: l10n) {
                        workspace.mobileRightOpen = false
                    }
                }
            case .none:
                EmptyView()
            }
        }
    }

    private var compactContextSheet: some View {
        NavigationStack {
            compactContextPane
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button(l10n.t("common.done")) {
                            workspace.mobileRightOpen = false
                        }
                        .accessibilityIdentifier("context-sheet-done")
                    }
                }
                .navigationTitle(l10n.t("workspace.sidebar.context"))
                .navigationBarTitleDisplayMode(.inline)
        }
        .presentationDetents([.medium, .large])
    }

    // MARK: - Drawer

    private var drawer: some View {
        ZStack(alignment: .leading) {
            Color.black.opacity(0.28)
                .ignoresSafeArea()
                .onTapGesture { workspace.mobileLeftOpen = false }

            WorkspaceSidebarView(
                store: store,
                l10n: l10n,
                workspace: workspace,
                onRequestImport: onRequestImport,
                onOpenSync: onOpenSync,
                onOpenGroupManager: onOpenGroupManager,
                onNavigate: { workspace.mobileLeftOpen = false }
            )
            .frame(width: 300)
            .background(ReinforceTheme.surface)
            .ignoresSafeArea(edges: .bottom)
            .transition(.move(edge: .leading))
        }
    }

    // MARK: - Resize handle

    private enum ResizeSide {
        case left
        case right
    }

    private func resizeHandle(side: ResizeSide) -> some View {
        ZStack {
            Rectangle()
                .fill(ReinforceTheme.border)
                .frame(width: 1)
            Rectangle()
                .fill(Color.clear)
                .frame(width: 14)
                .contentShape(Rectangle())
        }
        .frame(width: 14)
        .gesture(
            DragGesture(minimumDistance: 1)
                .onChanged { value in
                    if resizeStartWidth == nil {
                        resizeStartWidth = side == .left ? workspace.leftWidth : workspace.rightWidth
                    }
                    guard let start = resizeStartWidth else { return }
                    switch side {
                    case .left:
                        workspace.setLeftWidth(start + value.translation.width)
                    case .right:
                        workspace.setRightWidth(start - value.translation.width)
                    }
                }
                .onEnded { _ in
                    resizeStartWidth = nil
                }
        )
        .accessibilityLabel(
            side == .left
                ? l10n.t("workspace.sidebar.resizeLeft")
                : l10n.t("workspace.sidebar.resizeRight")
        )
    }
}
