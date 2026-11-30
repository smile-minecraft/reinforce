import Foundation

/// One knowledge point inside a note chapter.
struct NoteCardEntry: Identifiable, Hashable {
    let key: String
    let cardId: String
    let chapterId: String
    let chapterHeading: String
    let depth: Int

    var id: String { key }
}

/// A note chapter with only its direct knowledge points; nested chapters become
/// their own entries so the reading column is one continuous list.
struct NoteChapter: Identifiable {
    let id: String
    let heading: String
    let introMarkdown: String?
    let depth: Int
    let entries: [NoteCardEntry]
}

/// Turns the resolved note outline into the flat chapter/knowledge-point list the
/// reading column and the right-hand checklist both render.
enum NoteOutlineFlattener {
    struct Result {
        let chapters: [NoteChapter]
        let cardIds: [String]
    }

    static func flatten(nodes: [NoteOutlineNode], fallbackHeading: String) -> Result {
        var chapters: [NoteChapter] = []
        var allCardIds: [String] = []
        var orphanEntries: [NoteCardEntry] = []

        func flushOrphans() {
            guard !orphanEntries.isEmpty else { return }
            chapters.append(
                NoteChapter(
                    id: "sec-root-\(chapters.count)",
                    heading: fallbackHeading,
                    introMarkdown: nil,
                    depth: 0,
                    entries: orphanEntries
                )
            )
            orphanEntries = []
        }

        func walk(_ list: [NoteOutlineNode], prefix: String, depth: Int) {
            for (idx, node) in list.enumerated() {
                switch node {
                case .section(let heading, let introMarkdown, let children):
                    flushOrphans()
                    let sectionId = "\(prefix)-\(idx)"
                    var directEntries: [NoteCardEntry] = []
                    var nested: [NoteOutlineNode] = []
                    for (childIdx, child) in children.enumerated() {
                        switch child {
                        case .card(let summary):
                            allCardIds.append(summary.id)
                            directEntries.append(
                                NoteCardEntry(
                                    key: "\(sectionId)-card-\(childIdx)-\(summary.id)",
                                    cardId: summary.id,
                                    chapterId: sectionId,
                                    chapterHeading: heading,
                                    depth: depth
                                )
                            )
                        case .section:
                            nested.append(child)
                        }
                    }
                    chapters.append(
                        NoteChapter(
                            id: sectionId,
                            heading: heading,
                            introMarkdown: introMarkdown,
                            depth: depth,
                            entries: directEntries
                        )
                    )
                    if !nested.isEmpty {
                        walk(nested, prefix: sectionId, depth: depth + 1)
                    }
                case .card(let summary):
                    allCardIds.append(summary.id)
                    orphanEntries.append(
                        NoteCardEntry(
                            key: "\(prefix)-card-\(idx)-\(summary.id)",
                            cardId: summary.id,
                            chapterId: "\(prefix)-root",
                            chapterHeading: fallbackHeading,
                            depth: depth
                        )
                    )
                }
            }
        }

        walk(nodes, prefix: "sec", depth: 0)
        flushOrphans()

        return Result(chapters: chapters, cardIds: allCardIds)
    }
}
