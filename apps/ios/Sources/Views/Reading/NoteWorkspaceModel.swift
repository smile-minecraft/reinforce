import Foundation
import Observation

/// Remembers which knowledge points of one note were marked as read.
///
/// The state is per device and per note, keyed by the outline entry key so a card
/// that appears in two chapters can be read once in each place, matching the
/// checklist the right-hand pane shows.
struct NoteCheckedStore {
    static let keyPrefix = "reinforce.noteChecked."

    let noteId: String
    let defaults: UserDefaults

    init(noteId: String, defaults: UserDefaults = .standard) {
        self.noteId = noteId
        self.defaults = defaults
    }

    private var storageKey: String { Self.keyPrefix + noteId }

    func load() -> Set<String> {
        guard let stored = defaults.array(forKey: storageKey) as? [String] else {
            return []
        }
        return Set(stored)
    }

    func save(_ keys: Set<String>) {
        defaults.set(Array(keys).sorted(), forKey: storageKey)
    }
}

/// Reading-column state for one note tab: the flattened chapters, the resolved
/// cards, the read checklist and the scroll target the outline pane drives.
@MainActor
@Observable
final class NoteWorkspaceModel {
    let note: Note
    let store: AppStore
    let l10n: LocalizationManager

    private(set) var chapters: [NoteChapter] = []
    private(set) var cards: [String: KnowledgeCard] = [:]
    private(set) var relatedQuestionCounts: [String: Int] = [:]
    private(set) var checkedKeys: Set<String> = []

    var showChecked: Bool = false
    var focusTarget: String? = nil
    var errorMessage: String? = nil
    var practiceError: String? = nil

    private let checkedStore: NoteCheckedStore
    private var loaded = false

    init(note: Note, store: AppStore, l10n: LocalizationManager, defaults: UserDefaults = .standard) {
        self.note = note
        self.store = store
        self.l10n = l10n
        self.checkedStore = NoteCheckedStore(noteId: note.id, defaults: defaults)
        self.checkedKeys = checkedStore.load()
    }

    var allEntries: [NoteCardEntry] {
        chapters.flatMap(\.entries)
    }

    var totalCount: Int { allEntries.count }

    var checkedCount: Int {
        allEntries.reduce(0) { $0 + (checkedKeys.contains($1.key) ? 1 : 0) }
    }

    var allChecked: Bool {
        totalCount > 0 && checkedCount >= totalCount && !showChecked
    }

    var progressLabel: String {
        l10n.t("workspace.sidebar.checkedProgress", checkedCount, totalCount)
    }

    func isChecked(_ entry: NoteCardEntry) -> Bool {
        checkedKeys.contains(entry.key)
    }

    /// A checked point is folded away unless the learner asks to see read points.
    func isHidden(_ entry: NoteCardEntry) -> Bool {
        isChecked(entry) && !showChecked
    }

    func visibleEntries(in chapter: NoteChapter) -> [NoteCardEntry] {
        chapter.entries.filter { !isHidden($0) }
    }

    func isChapterHidden(_ chapter: NoteChapter) -> Bool {
        !chapter.entries.isEmpty && visibleEntries(in: chapter).isEmpty && !showChecked
    }

    func loadIfNeeded() {
        guard !loaded else { return }
        loaded = true
        load()
    }

    func load() {
        errorMessage = nil
        do {
            let nodes = try store.loadNoteOutline(noteId: note.id)
            let result = NoteOutlineFlattener.flatten(nodes: nodes, fallbackHeading: note.title)
            chapters = result.chapters

            var resolved: [String: KnowledgeCard] = [:]
            for cardId in Set(result.cardIds) {
                if let card = store.loadKnowledgeCard(id: cardId) {
                    resolved[cardId] = card
                }
            }
            cards = resolved

            var counts: [String: Int] = [:]
            for cardId in Set(result.cardIds) {
                counts[cardId] = (try? store.database.topicQuestionIds(cardIds: [cardId], limit: 100))?
                    .count ?? 0
            }
            relatedQuestionCounts = counts
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func toggleChecked(_ entry: NoteCardEntry) {
        if checkedKeys.contains(entry.key) {
            checkedKeys.remove(entry.key)
        } else {
            checkedKeys.insert(entry.key)
        }
        checkedStore.save(checkedKeys)
    }

    func resetChecked() {
        checkedKeys = []
        checkedStore.save(checkedKeys)
        showChecked = false
    }

    /// Outline row tap: reveal the entry when it is folded away, then scroll to it.
    func focus(_ entry: NoteCardEntry) {
        if isHidden(entry) {
            showChecked = true
        }
        focusTarget = entry.key
    }

    func clearFocus() {
        focusTarget = nil
    }

    func relatedQuestionCount(for cardId: String) -> Int {
        relatedQuestionCounts[cardId] ?? 0
    }

    /// Opens a topic drill over this knowledge point's linked questions.
    func practice(card: KnowledgeCard) {
        practiceError = nil
        do {
            let launched = try store.startTopicDrill(
                cardIds: [card.id],
                title: l10n.t("workspace.tabs.reviewWithTitle", card.title)
            )
            if !launched {
                practiceError = l10n.t("workspace.sidebar.noRelatedQuestions")
            }
        } catch {
            practiceError = error.localizedDescription
        }
    }
}
