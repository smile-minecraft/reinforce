import SwiftUI

/// What the right-hand column shows for the active tab.
enum WorkspaceContextPane {
    case none
    case noteOutline
    case questions

    var isAvailable: Bool { self != .none }
}

enum WorkspaceTabKind: String, Hashable {
    case home
    case note
    case card
    case question
    case study
    case practical
    case session

    var iconName: String {
        switch self {
        case .home: return "book.closed"
        case .note: return "doc.text"
        case .card: return "square.stack.3d.up"
        case .question: return "questionmark.circle"
        case .study: return "checklist"
        case .practical: return "timer"
        case .session: return "graduationcap"
        }
    }
}

/// One open workspace tab. Tabs own their page state so switching tabs never
/// reloads a note, and a session keeps its timers while another tab is in front.
@MainActor
@Observable
final class WorkspaceTab: Identifiable {
    let id: String
    let kind: WorkspaceTabKind
    /// Localized title for built-in pages; recomputed on language change.
    let titleKey: String?
    var title: String
    let resourceId: String?
    let note: NoteWorkspaceModel?
    let quiz: QuizSessionViewModel?

    init(
        id: String,
        kind: WorkspaceTabKind,
        title: String,
        titleKey: String? = nil,
        resourceId: String? = nil,
        note: NoteWorkspaceModel? = nil,
        quiz: QuizSessionViewModel? = nil
    ) {
        self.id = id
        self.kind = kind
        self.title = title
        self.titleKey = titleKey
        self.resourceId = resourceId
        self.note = note
        self.quiz = quiz
    }

    var contextPane: WorkspaceContextPane {
        if note != nil { return .noteOutline }
        if quiz != nil { return .questions }
        return .none
    }

    func displayTitle(_ l10n: LocalizationManager) -> String {
        if let titleKey { return l10n.t(titleKey) }
        return title
    }
}
