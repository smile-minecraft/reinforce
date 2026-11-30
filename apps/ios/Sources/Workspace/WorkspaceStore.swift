import Foundation
import Observation

/// Open tabs plus the three-column layout preferences.
///
/// Layout survives relaunches (widths and which sidebar is open), while the tab
/// set lives with the app session because a tab can hold a running quiz session.
@MainActor
@Observable
final class WorkspaceStore {
    static let homeTabId = "home"
    static let studyTabId = "study"
    static let practicalTabId = "practical"

    enum LayoutKey {
        static let leftOpen = "reinforce.workspace.leftOpen"
        static let rightOpen = "reinforce.workspace.rightOpen"
        static let leftWidth = "reinforce.workspace.leftWidth"
        static let rightWidth = "reinforce.workspace.rightWidth"

        static let leftWidthRange: ClosedRange<CGFloat> = 190...360
        static let rightWidthRange: ClosedRange<CGFloat> = 220...420
    }

    private let store: AppStore
    private let l10n: LocalizationManager
    private let defaults: UserDefaults

    private(set) var tabs: [WorkspaceTab] = []
    private(set) var activeTabId: String = WorkspaceStore.homeTabId

    var leftOpen: Bool {
        didSet { defaults.set(leftOpen, forKey: LayoutKey.leftOpen) }
    }
    var rightOpen: Bool {
        didSet { defaults.set(rightOpen, forKey: LayoutKey.rightOpen) }
    }
    var leftWidth: CGFloat {
        didSet { defaults.set(Double(leftWidth), forKey: LayoutKey.leftWidth) }
    }
    var rightWidth: CGFloat {
        didSet { defaults.set(Double(rightWidth), forKey: LayoutKey.rightWidth) }
    }

    var mobileLeftOpen: Bool = false
    var mobileRightOpen: Bool = false

    init(store: AppStore, l10n: LocalizationManager, defaults: UserDefaults = .standard) {
        self.store = store
        self.l10n = l10n
        self.defaults = defaults

        let savedLeft = defaults.object(forKey: LayoutKey.leftOpen) as? Bool
        let savedRight = defaults.object(forKey: LayoutKey.rightOpen) as? Bool
        let savedLeftWidth = CGFloat(defaults.double(forKey: LayoutKey.leftWidth))
        let savedRightWidth = CGFloat(defaults.double(forKey: LayoutKey.rightWidth))

        self.leftOpen = savedLeft ?? true
        self.rightOpen = savedRight ?? true
        self.leftWidth = Self.clamp(savedLeftWidth > 0 ? savedLeftWidth : 232, to: LayoutKey.leftWidthRange)
        self.rightWidth = Self.clamp(savedRightWidth > 0 ? savedRightWidth : 292, to: LayoutKey.rightWidthRange)

        let home = makeHomeTab()
        tabs = [home]
        activeTabId = home.id
    }

    var activeTab: WorkspaceTab? {
        tabs.first { $0.id == activeTabId }
    }

    var canShowContextPane: Bool {
        activeTab?.contextPane.isAvailable ?? false
    }

    var sessionTabs: [WorkspaceTab] {
        tabs.filter { $0.kind == .session }
    }

    // MARK: - Opening

    func openHome() {
        activateExistingOrInsert(makeHomeTab())
    }

    func openStudy() {
        activateExistingOrInsert(makeStudyTab())
    }

    func openPractical() {
        activateExistingOrInsert(makePracticalTab())
    }

    func openNote(_ note: Note) {
        let id = "note:\(note.id)"
        if let existing = tabs.first(where: { $0.id == id }) {
            activate(existing.id)
            return
        }
        let model = NoteWorkspaceModel(note: note, store: store, l10n: l10n)
        insert(
            WorkspaceTab(
                id: id,
                kind: .note,
                title: note.title,
                resourceId: note.id,
                note: model
            )
        )
    }

    func openCard(id: String) {
        let tabId = "card:\(id)"
        if let existing = tabs.first(where: { $0.id == tabId }) {
            activate(existing.id)
            return
        }
        let title = store.loadKnowledgeCard(id: id)?.title ?? l10n.t("workspace.tabs.card")
        insert(
            WorkspaceTab(
                id: tabId,
                kind: .card,
                title: title,
                resourceId: id
            )
        )
    }

    func openQuestion(id: String) {
        let tabId = "question:\(id)"
        if let existing = tabs.first(where: { $0.id == tabId }) {
            activate(existing.id)
            return
        }
        let title: String = {
            guard let question = store.loadQuestionCard(id: id) else {
                return l10n.t("question.detailTitle")
            }
            if let no = question.questionNo {
                return l10n.t("workspace.sidebar.questionNumber", Int(no))
            }
            return l10n.t("question.detailTitle")
        }()
        insert(
            WorkspaceTab(
                id: tabId,
                kind: .question,
                title: title,
                resourceId: id
            )
        )
    }

    func openSession(_ launch: ActiveQuizLaunch) {
        let viewModel = QuizSessionViewModel(
            session: launch.session,
            database: store.database,
            userId: store.userId,
            mode: launch.mode,
            secondsPerQuestion: launch.secondsPerQuestion,
            totalTimeSecs: launch.totalTimeSecs,
            title: launch.title
        )
        let title = launch.title ?? defaultSessionTitle(launch.mode)
        insert(
            WorkspaceTab(
                id: "session:\(launch.id.uuidString)",
                kind: .session,
                title: title,
                quiz: viewModel
            )
        )
    }

    // MARK: - Tab management

    func activate(_ tabId: String) {
        guard tabs.contains(where: { $0.id == tabId }) else { return }
        activeTabId = tabId
    }

    func close(_ tabId: String) {
        guard let index = tabs.firstIndex(where: { $0.id == tabId }) else { return }
        let closing = tabs[index]
        closing.quiz?.stopTimer()

        var remaining = tabs
        remaining.remove(at: index)
        if remaining.isEmpty {
            let home = makeHomeTab()
            remaining = [home]
        }
        tabs = remaining

        if activeTabId == tabId {
            let next = remaining[min(index, remaining.count - 1)]
            activeTabId = next.id
        }

        if closing.kind == .session {
            store.sessionTabClosed()
        }
    }

    func updateTitle(tabId: String, title: String) {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let tab = tabs.first(where: { $0.id == tabId }) else { return }
        tab.title = trimmed
    }

    func setLeftWidth(_ width: CGFloat) {
        leftWidth = Self.clamp(width, to: LayoutKey.leftWidthRange)
    }

    func setRightWidth(_ width: CGFloat) {
        rightWidth = Self.clamp(width, to: LayoutKey.rightWidthRange)
    }

    func toggleLeft() {
        leftOpen.toggle()
    }

    func toggleRight() {
        rightOpen.toggle()
    }

    // MARK: - Helpers

    private func makeHomeTab() -> WorkspaceTab {
        WorkspaceTab(
            id: Self.homeTabId,
            kind: .home,
            title: l10n.t("workspace.tabs.home"),
            titleKey: "workspace.tabs.home"
        )
    }

    private func makeStudyTab() -> WorkspaceTab {
        WorkspaceTab(
            id: Self.studyTabId,
            kind: .study,
            title: l10n.t("workspace.tabs.study"),
            titleKey: "workspace.tabs.study"
        )
    }

    private func makePracticalTab() -> WorkspaceTab {
        WorkspaceTab(
            id: Self.practicalTabId,
            kind: .practical,
            title: l10n.t("workspace.tabs.practical"),
            titleKey: "workspace.tabs.practical"
        )
    }

    private func defaultSessionTitle(_ mode: SessionMode) -> String {
        switch mode {
        case .dailyDue: return l10n.t("study.modes.daily_due.name")
        case .fullExam: return l10n.t("study.modes.full_exam.name")
        case .topicDrill: return l10n.t("study.modes.topic_drill.name")
        case .practicalExam: return l10n.t("study.modes.practical_exam.name")
        case .weaknessDrill: return l10n.t("study.modes.weakness_drill.name")
        }
    }

    private func activateExistingOrInsert(_ tab: WorkspaceTab) {
        if let existing = tabs.first(where: { $0.id == tab.id }) {
            activate(existing.id)
        } else {
            insert(tab)
        }
    }

    private func insert(_ tab: WorkspaceTab) {
        tabs.append(tab)
        activeTabId = tab.id
    }

    private static func clamp(_ value: CGFloat, to range: ClosedRange<CGFloat>) -> CGFloat {
        min(range.upperBound, max(range.lowerBound, value))
    }
}
