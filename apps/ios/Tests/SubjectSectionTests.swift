import Foundation
import XCTest
@testable import Reinforce

private final class SectionCredentialStore: CredentialStoreProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var stored: StoredServerSession?

    init(session: StoredServerSession?) {
        self.stored = session
    }

    func loadSession() throws -> StoredServerSession? {
        lock.lock()
        defer { lock.unlock() }
        return stored
    }

    func saveSession(_ session: StoredServerSession) throws {
        lock.lock()
        defer { lock.unlock() }
        stored = session
    }

    func deleteSession() throws {
        lock.lock()
        defer { lock.unlock() }
        stored = nil
    }
}

private final class SectionNetworkMonitor: NetworkMonitorProtocol {
    var isOnline: Bool = true
    var onStatusChange: ((Bool) -> Void)?
    func start() {}
    func stop() {}
}

/// Covers the library split into "mine" and "public" after a content sync.
final class SubjectSectionTests: XCTestCase {
    private var tempDir: URL!

    private let accountA = "01900000-0000-7000-8000-0000000000a1"
    private let accountB = "01900000-0000-7000-8000-0000000000b2"
    private let examSetId = "01900000-0000-7000-8000-0000000000c3"
    private let privateQuestionId = "01900000-0000-7000-8000-0000000000d4"
    private let publicQuestionId = "01900000-0000-7000-8000-0000000000e5"
    private let now = "2026-01-02T00:00:00.000000Z"

    override func setUpWithError() throws {
        tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("reinforce-section-tests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        if let tempDir {
            try? FileManager.default.removeItem(at: tempDir)
        }
    }

    private func databaseURL() -> URL {
        tempDir.appendingPathComponent("reinforce.db")
    }

    private func blobsURL() -> URL {
        tempDir.appendingPathComponent("blobs", isDirectory: true)
    }

    /// One synced library: account A owns a private physics question and one
    /// public physics question under the same subject name.
    private func syncedSnapshot() -> String {
        let examSet = """
        {"op":"exam_set","data":{"id":"\(examSetId)","subject":"physics","title":"shared set",\
        "source_kind":"original","exam_year":null,"source_resource_id":null,"expected_questions":null,\
        "metadata":{},"is_complete":true,"owner_user_id":"\(accountA)","visibility":"public"}}
        """
        func question(id: String, no: Int, title: String, visibility: String) -> String {
            """
            {"op":"question_card","data":{"id":"\(id)","exam_set_id":"\(examSetId)",\
            "question_group_id":null,"question_no":\(no),"subject":"physics","topics":[],\
            "stem_blocks":[{"type":"markdown","text":"\(title)"}],"explanation_blocks":[],\
            "anchor_ids":[],"question_type":"single_choice","grading_mode":"exact",\
            "options":[{"key":"A","content":"yes","explanation":null,"linked_card_ids":[]}],\
            "answer":["A"],"accepted_answers":[],"answer_source_kind":"official",\
            "answer_basis":null,"duplicate_question_id":null,"status":"published",\
            "verification":"verified","unsure_count":0,"metadata":{},\
            "created_at":"\(now)","updated_at":"\(now)",\
            "owner_user_id":"\(accountA)","visibility":"\(visibility)"}}
            """
        }
        return [
            examSet,
            question(id: privateQuestionId, no: 1, title: "A private question", visibility: "private"),
            question(id: publicQuestionId, no: 2, title: "A public question", visibility: "public")
        ].joined(separator: "\n")
    }

    /// Imports the snapshot and returns a store browsing it as the given
    /// account. A `nil` account leaves the device unbound, so the local profile
    /// is the viewer.
    @MainActor
    private func makeStore(viewing account: String?) throws -> AppStore {
        let database = try LocalDatabase.openWithBlobs(
            databasePath: databaseURL().path,
            blobsDir: blobsURL().path
        )
        _ = try database.importContentSnapshot(
            bundleJsonl: syncedSnapshot(),
            assetsDir: nil
        )

        let defaults = UserDefaults(suiteName: "section-tests-\(UUID().uuidString)")!
        let session = account.map {
            StoredServerSession(
                serverURL: "http://127.0.0.1:3000",
                authMode: .invite,
                remoteUserId: $0,
                role: "owner",
                username: "owner",
                sessionCookie: "section-cookie"
            )
        }
        return try AppStore(
            databaseURL: databaseURL(),
            blobsURL: blobsURL(),
            userDefaults: defaults,
            launchArguments: [],
            credentialStore: SectionCredentialStore(session: session),
            networkMonitor: SectionNetworkMonitor()
        )
    }

    @MainActor
    func testSyncedLibrarySplitsIntoMineAndPublic() throws {
        _ = try LocalDatabase.openWithBlobs(
            databasePath: databaseURL().path,
            blobsDir: blobsURL().path
        )
        let store = try makeStore(viewing: accountA)

        XCTAssertEqual(store.viewerUserId, accountA, "a synced device browses as the server account")

        let mine = store.mySubjects
        XCTAssertEqual(
            mine.map(\.subject),
            ["physics", "physics"],
            "the viewer owns both physics scopes: its private rows and its own public rows"
        )
        XCTAssertTrue(
            mine.contains { $0.visibility == .private },
            "the private scope belongs to mine: \(mine)"
        )
        XCTAssertEqual(
            mine.first { $0.visibility == .private }?.questionCardCount,
            1,
            "the private section counts the private question"
        )

        XCTAssertTrue(
            store.publicSubjects.isEmpty,
            "the shared public scope has no owner other than the viewer here: \(store.publicSubjects)"
        )
    }

    @MainActor
    func testAnotherAccountOnlySeesThePublicSection() throws {
        _ = try LocalDatabase.openWithBlobs(
            databasePath: databaseURL().path,
            blobsDir: blobsURL().path
        )
        let store = try makeStore(viewing: accountB)

        XCTAssertTrue(store.mySubjects.isEmpty, "B owns nothing yet: \(store.mySubjects)")
        XCTAssertEqual(store.publicSubjects.map(\.subject), ["physics"])
        XCTAssertEqual(store.publicSubjects.first?.ownerUserId, accountA)
        XCTAssertEqual(
            store.publicSubjects.first?.questionCardCount,
            1,
            "A's private question stays hidden from B"
        )

        XCTAssertFalse(
            store.notes.contains { $0.ownerUserId == accountA && $0.visibility == .private },
            "no private row of A reaches B"
        )
    }

    func testSubjectScopeIdentitySeparatesSections() {
        let privateScope = SubjectSummary(
            subject: "physics",
            visibility: .private,
            ownerUserId: accountA,
            noteCount: 0,
            knowledgeCardCount: 0,
            examSetCount: 0,
            questionCardCount: 1
        )
        let publicScope = SubjectSummary(
            subject: "physics",
            visibility: .public,
            ownerUserId: accountA,
            noteCount: 0,
            knowledgeCardCount: 0,
            examSetCount: 1,
            questionCardCount: 1
        )

        XCTAssertNotEqual(
            AppStore.subjectScopeID(privateScope),
            AppStore.subjectScopeID(publicScope),
            "the same subject name in both sections must not collide in a ForEach"
        )
        XCTAssertEqual(
            AppStore.subjectScopeID(privateScope),
            AppStore.subjectScopeID(privateScope)
        )
    }

    @MainActor
    func testViewerSubjectExamOnlyHoldsReadableQuestions() throws {
        _ = try LocalDatabase.openWithBlobs(
            databasePath: databaseURL().path,
            blobsDir: blobsURL().path
        )
        let ownerStore = try makeStore(viewing: accountA)
        XCTAssertTrue(
            try ownerStore.startSubjectExam(subjects: ["physics"], title: "mine"),
            "the owner can drill the subject"
        )
        let ownerLaunch = try XCTUnwrap(ownerStore.consumeSessionLaunch())
        let ownerIds = try ownerLaunch.session.questions().map(\.id)
        XCTAssertEqual(
            Set(ownerIds),
            [privateQuestionId, publicQuestionId],
            "the owner's paper holds both readable questions"
        )
        ownerStore.sessionTabClosed()
    }

    @MainActor
    func testSubjectExamRejectsAnEmptyScope() throws {
        _ = try LocalDatabase.openWithBlobs(
            databasePath: databaseURL().path,
            blobsDir: blobsURL().path
        )
        let store = try makeStore(viewing: accountA)
        XCTAssertFalse(try store.startSubjectExam(subjects: ["   "], title: "empty"))
        XCTAssertNil(store.pendingSessionLaunch)
    }
}
