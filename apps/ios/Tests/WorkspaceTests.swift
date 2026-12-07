import SwiftUI
import XCTest
@testable import Reinforce

final class WorkspaceTests: XCTestCase {
    private var tempDir: URL!

    override func setUpWithError() throws {
        tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("reinforce-workspace-tests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        if let tempDir {
            try? FileManager.default.removeItem(at: tempDir)
        }
    }

    private func fixtureURL(_ name: String) throws -> URL {
        let bundle = Bundle(for: Self.self)
        guard let url = bundle.url(forResource: name, withExtension: nil) else {
            throw XCTSkip("Missing test fixture folder: \(name)")
        }
        return url
    }

    private func group(
        _ id: String,
        parent: String? = nil,
        name: String,
        subjects: [String] = [],
        sortOrder: Int32 = 0,
        ownerUserId: String? = nil
    ) -> SubjectGroup {
        SubjectGroup(
            id: id,
            parentId: parent,
            name: name,
            sortOrder: sortOrder,
            subjects: subjects,
            createdAt: "2026-01-01T00:00:00Z",
            updatedAt: "2026-01-01T00:00:00Z",
            ownerUserId: ownerUserId
        )
    }

    // MARK: - Subject folders

    func testSubjectGroupTreeBuildsNestedFoldersWithResolvedSubjects() {
        let groups = [
            group("root", name: "Basic Sciences", subjects: ["physics"], sortOrder: 0),
            group("child", parent: "root", name: "Midterm", subjects: ["chemistry"], sortOrder: 1),
            group("grandchild", parent: "child", name: "Week 1", subjects: ["biology"], sortOrder: 0),
            group("other", name: "Clinical", subjects: ["anatomy"], sortOrder: 1)
        ]

        let tree = SubjectGroupTree.build(groups)
        XCTAssertEqual(tree.map(\.name), ["Basic Sciences", "Clinical"])
        XCTAssertEqual(tree[0].children.map(\.name), ["Midterm"])
        XCTAssertEqual(tree[0].children[0].children.map(\.name), ["Week 1"])
        XCTAssertEqual(tree[0].resolvedSubjects, ["biology", "chemistry", "physics"])
        XCTAssertEqual(tree[0].children[0].resolvedSubjects, ["biology", "chemistry"])
        XCTAssertEqual(tree[1].resolvedSubjects, ["anatomy"])

        let flat = SubjectGroupTree.flatten(tree)
        XCTAssertEqual(flat.map(\.name), ["Basic Sciences", "Midterm", "Week 1", "Clinical"])
        XCTAssertEqual(flat.map(\.depth), [0, 1, 2, 0])
    }

    func testSubjectGroupTreePromotesOrphansAndBreaksCycles() {
        let groups = [
            group("a", parent: "b", name: "A"),
            group("b", parent: "a", name: "B"),
            group("orphan", parent: "missing", name: "Orphan"),
            group("self", parent: "self", name: "Self")
        ]

        let tree = SubjectGroupTree.build(groups)
        // A parent cycle has no top-level entry, so only the promoted orphan is
        // reachable; the builder must not recurse forever or duplicate a folder.
        XCTAssertEqual(tree.map(\.name), ["Orphan"])
        XCTAssertEqual(SubjectGroupTree.flatten(tree).map(\.id), ["orphan"])

        // Reachable data with a repeated node is cut at the repeat instead of looping.
        let reachable = SubjectGroupTree.build([
            group("root", name: "Root"),
            group("child", parent: "root", name: "Child")
        ])
        let flat = SubjectGroupTree.flatten(reachable)
        XCTAssertEqual(flat.map(\.id), ["root", "child"])
        XCTAssertEqual(Set(flat.map(\.id)).count, flat.count, "Each folder appears once")
    }

    func testSubjectGroupEditorBlocksMovingIntoOwnDescendant() {
        let groups = [
            group("root", name: "Root"),
            group("child", parent: "root", name: "Child"),
            group("other", name: "Other")
        ]

        XCTAssertTrue(SubjectGroupTree.isDescendantOrSelf(groups, candidateParentId: "root", nodeId: "root"))
        XCTAssertTrue(SubjectGroupTree.isDescendantOrSelf(groups, candidateParentId: "child", nodeId: "root"))
        XCTAssertFalse(SubjectGroupTree.isDescendantOrSelf(groups, candidateParentId: "other", nodeId: "root"))
        XCTAssertFalse(SubjectGroupTree.isDescendantOrSelf(groups, candidateParentId: nil, nodeId: "root"))

        let candidates = SubjectGroupTree.parentCandidates(groups, excluding: "root")
        XCTAssertEqual(candidates.map(\.id), ["other"])
    }

    func testSubjectGroupCRUDPersistsNestedFolders() throws {
        let dbPath = tempDir.appendingPathComponent("groups.db").path
        let blobsPath = tempDir.appendingPathComponent("blobs").path
        let db = try LocalDatabase.openWithBlobs(databasePath: dbPath, blobsDir: blobsPath)
        _ = try db.importBundle(bundlePath: try fixtureURL("demo").path)

        let parent = try db.createSubjectGroup(
            parentId: nil,
            name: "Basic Sciences",
            subjects: ["physics"],
            sortOrder: 0
        )
        let child = try db.createSubjectGroup(
            parentId: parent.id,
            name: "Midterm",
            subjects: [],
            sortOrder: 0
        )

        XCTAssertEqual(try db.resolveGroupSubjects(groupId: parent.id), ["physics"])
        XCTAssertEqual(try db.resolveGroupSubjects(groupId: child.id), [])

        _ = try db.updateSubjectGroup(
            id: child.id,
            parentId: parent.id,
            name: "Midterm 1",
            subjects: ["physics"],
            sortOrder: 3
        )
        let listed = try db.subjectGroups()
        XCTAssertEqual(listed.count, 2)
        let updatedChild = try XCTUnwrap(listed.first { $0.id == child.id })
        XCTAssertEqual(updatedChild.name, "Midterm 1")
        XCTAssertEqual(updatedChild.sortOrder, 3)
        XCTAssertEqual(try db.resolveGroupSubjects(groupId: parent.id), ["physics"])

        XCTAssertTrue(try db.deleteSubjectGroup(id: parent.id))
        XCTAssertEqual(try db.subjectGroups().count, 0, "Deleting a folder removes its descendants")
    }

    // MARK: - Confidence and question units

    func testFiveLevelConfidenceMapsToStoredConfidence() {
        XCTAssertEqual(Confidence5.certain.core, .certain)
        XCTAssertEqual(Confidence5.fairlySure.core, .certain)
        XCTAssertEqual(Confidence5.hesitant.core, .split)
        XCTAssertEqual(Confidence5.unfamiliar.core, .split)
        XCTAssertEqual(Confidence5.unfamiliar.impliedErrorTag, "concept_gap")
        XCTAssertEqual(Confidence5.guessed.core, .guessed)
        XCTAssertNil(Confidence5.certain.impliedErrorTag)

        XCTAssertEqual(Confidence5.from(confidence: .certain, errorTags: []), .certain)
        XCTAssertEqual(Confidence5.from(confidence: .split, errorTags: []), .hesitant)
        XCTAssertEqual(Confidence5.from(confidence: .split, errorTags: ["concept_gap"]), .unfamiliar)
        XCTAssertEqual(Confidence5.from(confidence: .guessed, errorTags: ["concept_gap"]), .guessed)
    }

    func testQuestionUnitsGroupSharedVignettesAndBucketBySubject() throws {
        let dbPath = tempDir.appendingPathComponent("units.db").path
        let blobsPath = tempDir.appendingPathComponent("blobs").path
        let db = try LocalDatabase.openWithBlobs(databasePath: dbPath, blobsDir: blobsPath)
        _ = try db.importBundle(bundlePath: try fixtureURL("demo").path)

        let examSets = try db.examSets(subject: nil, limit: 10)
        let examSetId = try XCTUnwrap(examSets.first?.examSet.id)
        var questions = try db.questionCards(examSetId: examSetId, limit: 20)
        XCTAssertGreaterThan(questions.count, 2)

        // Give the first two questions a shared vignette so they must travel together.
        questions[0].questionGroupId = "group-1"
        questions[1].questionGroupId = "group-1"
        let group = QuestionGroup(
            id: "group-1",
            examSetId: examSetId,
            title: "Shared vignette",
            sharedStemBlocksJson: "[]",
            ownerUserId: questions[0].ownerUserId,
            visibility: questions[0].visibility
        )

        let units = QuestionUnits.build(
            questions: questions,
            groups: ["group-1": group],
            examSets: [examSetId: examSets[0].examSet]
        )

        XCTAssertEqual(units.count, questions.count - 1)
        XCTAssertEqual(units[0].items.count, 2)
        XCTAssertEqual(units[0].groupId, "group-1")
        XCTAssertEqual(units[0].items.map(\.sessionIndex), [0, 1])
        XCTAssertEqual(units[1].items.map(\.sessionIndex), [2])
        XCTAssertEqual(QuestionUnits.unitIndex(forSessionIndex: 1, in: units), 0)
        XCTAssertEqual(QuestionUnits.unitIndex(forSessionIndex: 3, in: units), 2)

        let buckets = QuestionUnits.grouped(units, ungroupedExamLabel: "General")
        XCTAssertEqual(buckets.map(\.subject), ["physics"])
        XCTAssertEqual(buckets[0].exams.count, 1)
        XCTAssertEqual(buckets[0].exams[0].units.count, units.count)
    }

    // MARK: - Note reading list

    func testNoteOutlineFlattenerKeepsNestedChaptersAndOrphans() {
        func card(_ id: String) -> NoteOutlineNode {
            .card(
                card: KnowledgeCardSummary(
                    id: id,
                    subject: "physics",
                    topics: [],
                    title: "Card \(id)",
                    status: .published,
                    verification: .verified
                )
            )
        }

        let nodes: [NoteOutlineNode] = [
            card("orphan-1"),
            .section(
                heading: "Chapter A",
                introMarkdown: "intro",
                children: [
                    card("a-1"),
                    .section(heading: "Chapter A.1", introMarkdown: nil, children: [card("a-1-1")]),
                    card("a-2")
                ]
            ),
            .section(heading: "Chapter B", introMarkdown: nil, children: [])
        ]

        let result = NoteOutlineFlattener.flatten(nodes: nodes, fallbackHeading: "Note title")

        XCTAssertEqual(result.chapters.map(\.heading), ["Note title", "Chapter A", "Chapter A.1", "Chapter B"])
        XCTAssertEqual(result.chapters[0].entries.map(\.cardId), ["orphan-1"])
        XCTAssertEqual(result.chapters[1].entries.map(\.cardId), ["a-1", "a-2"])
        XCTAssertEqual(result.chapters[1].introMarkdown, "intro")
        XCTAssertEqual(result.chapters[2].entries.map(\.cardId), ["a-1-1"])
        XCTAssertEqual(result.chapters[3].entries.count, 0)
        XCTAssertEqual(result.cardIds.count, 4)
        XCTAssertEqual(Set(result.chapters.flatMap(\.entries).map(\.key)).count, 4)
    }

    func testNoteCheckedStoreRoundTripsPerNote() {
        let suiteName = "reinforce.tests.checked.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let first = NoteCheckedStore(noteId: "note-a", defaults: defaults)
        XCTAssertEqual(first.load(), [])
        first.save(["sec-0-card-1", "sec-1-card-0"])

        let reopened = NoteCheckedStore(noteId: "note-a", defaults: defaults)
        XCTAssertEqual(reopened.load(), ["sec-0-card-1", "sec-1-card-0"])

        let otherNote = NoteCheckedStore(noteId: "note-b", defaults: defaults)
        XCTAssertEqual(otherNote.load(), [], "Checklists are per note")
    }

    // MARK: - Free question selection

    @MainActor
    func testSessionFreeSelectionStoresAnswersPerIndex() throws {
        let dbPath = tempDir.appendingPathComponent("select.db").path
        let blobsPath = tempDir.appendingPathComponent("blobs").path
        let db = try LocalDatabase.openWithBlobs(databasePath: dbPath, blobsDir: blobsPath)
        _ = try db.importBundle(bundlePath: try fixtureURL("demo").path)
        let userId = try db.createUser(displayName: "Selector")

        let options = BuildOptions(
            questionLimit: 20,
            newCardLimit: 20,
            totalTimeSecs: nil,
            secondsPerQuestion: 30,
            affectsScheduling: false,
            pinRadius: 0.06,
            pinAspectRatio: nil
        )
        let examSets = try db.examSets(subject: nil, limit: 10)
        let examSetId = try XCTUnwrap(examSets.first?.examSet.id)
        let session = try db.createFullExamSession(examSetId: examSetId, options: options)
        let now = StudyTimestamp.rfc3339()
        try session.start(now: now)
        let questions = try session.questions()
        XCTAssertEqual(questions.count, 4)

        // Jump straight to the last question instead of walking the set.
        let state = try session.selectIndex(index: 3, now: now)
        guard case .inProgress(let index) = state else {
            return XCTFail("Expected inProgress after selecting index 3, got \(state)")
        }
        XCTAssertEqual(index, 3)

        // Answer it in place: the session must not advance.
        _ = try session.submitAnswerAt(
            index: 3,
            answer: QuizAnswer(submission: .text(value: "-"), confidence: .certain, errorTags: []),
            now: now
        )
        let records = try session.answers()
        XCTAssertEqual(records.map(\.index), [3])
        if case .inProgress(let stillIndex) = try session.state() {
            XCTAssertEqual(stillIndex, 3, "Free selection must not advance the index on submit")
        } else {
            XCTFail("Expected inProgress state after submit_answer_at")
        }

        // Re-answering the same index replaces instead of appending.
        _ = try session.submitAnswerAt(
            index: 3,
            answer: QuizAnswer(submission: .text(value: "still -"), confidence: .guessed, errorTags: ["time_pressure"]),
            now: now
        )
        let replaced = try session.answers()
        XCTAssertEqual(replaced.count, 1)
        XCTAssertEqual(replaced[0].confidence, .guessed)

        _ = try session.finish(now: now)
    }
}
