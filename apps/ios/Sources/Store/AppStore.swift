import Foundation
import Observation

enum StudyTimestamp {
    private static let formatter: ISO8601DateFormatter = {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return f
    }()

    static func rfc3339(_ date: Date = Date()) -> String {
        formatter.string(from: date)
    }
}

struct ActiveQuizLaunch: Identifiable {
    let id = UUID()
    let session: QuizSessionHandle
    let mode: SessionMode
    let secondsPerQuestion: Int?
    let totalTimeSecs: Int?
    /// Tab title for the launched session; falls back to the mode name.
    let title: String?
}

@MainActor
@Observable
final class AppStore {
    static let localUserIdKey = "reinforce.localUserId"

    let database: LocalDatabase
    let databaseURL: URL
    let blobsURL: URL
    let userId: String
    let uiTestImportPath: String?
    let syncManager: SyncManager

    var subjects: [SubjectSummary] = []
    var subjectGroups: [SubjectGroup] = []
    var notes: [Note] = []
    var knowledgeCards: [KnowledgeCard] = []
    var examSets: [ExamSetSummary] = []
    var dueQuestions: [DueQuestion] = []
    var weaknessReport: WeaknessReport?
    var scheduledCardCount: Int = 0
    var totalAttemptCount: Int = 0

    var selectedSubject: String? = nil
    /// Nested folder the learner filters the library and sessions by.
    var selectedGroupId: String? = nil
    var importBannerMessage: String? = nil
    var importErrorMessage: String? = nil
    /// One-shot session handoff: the workspace turns it into a session tab.
    var pendingSessionLaunch: ActiveQuizLaunch? = nil
    var pendingDeepLink: DeepLinkTarget? = nil

    private var blobPathCache: [String: URL] = [:]

    init(
        databaseURL: URL? = nil,
        blobsURL: URL? = nil,
        userDefaults: UserDefaults = .standard,
        launchArguments: [String] = ProcessInfo.processInfo.arguments,
        apiClient: ReinforceAPIClient = ReinforceAPIClient(),
        credentialStore: CredentialStoreProtocol = KeychainCredentialStore(),
        networkMonitor: NetworkMonitorProtocol = PathNetworkMonitor()
    ) throws {
        let reset = launchArguments.contains("-uitest-reset")
        let resolvedDB: URL
        let resolvedBlobs: URL

        if let databaseURL, let blobsURL {
            resolvedDB = databaseURL
            resolvedBlobs = blobsURL
        } else {
            let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first!
            let appDir = support.appendingPathComponent("Reinforce", isDirectory: true)
            if reset {
                try? FileManager.default.removeItem(at: appDir)
                userDefaults.removeObject(forKey: Self.localUserIdKey)
            }
            try FileManager.default.createDirectory(at: appDir, withIntermediateDirectories: true)
            resolvedDB = appDir.appendingPathComponent("reinforce.db")
            resolvedBlobs = appDir.appendingPathComponent("blobs", isDirectory: true)
        }

        if let idx = launchArguments.firstIndex(of: "-uitest-import-path"),
           idx + 1 < launchArguments.count {
            self.uiTestImportPath = launchArguments[idx + 1]
        } else {
            self.uiTestImportPath = nil
        }

        self.databaseURL = resolvedDB
        self.blobsURL = resolvedBlobs
        self.database = try LocalDatabase.openWithBlobs(
            databasePath: resolvedDB.path,
            blobsDir: resolvedBlobs.path
        )

        if let savedUser = userDefaults.string(forKey: Self.localUserIdKey), !savedUser.isEmpty {
            self.userId = savedUser
        } else {
            let created = try database.createUser(displayName: "Local Learner")
            userDefaults.set(created, forKey: Self.localUserIdKey)
            self.userId = created
        }

        self.syncManager = SyncManager(
            database: database,
            blobsURL: resolvedBlobs,
            localUserId: userId,
            apiClient: apiClient,
            credentialStore: credentialStore,
            networkMonitor: networkMonitor,
            userDefaults: userDefaults,
            resetState: reset
        )

        self.syncManager.onDataMutated = { [weak self] mediaUpdated in
            guard let self else { return }
            if mediaUpdated {
                MediaAssetCache.shared.clear()
            }
            self.refreshAll()
        }

        if let idx = launchArguments.firstIndex(of: "-uitest-open-url"),
           idx + 1 < launchArguments.count,
           let url = URL(string: launchArguments[idx + 1]) {
            self.pendingDeepLink = DeepLinkParser.parse(url)
        }

        refreshAll()
    }

    var isEmptyLibrary: Bool {
        notes.isEmpty && knowledgeCards.isEmpty && examSets.isEmpty
    }

    /// The account the library is browsed as.
    ///
    /// A synced device reads the shared server library, so the signed-in
    /// server account decides which private rows are visible; a device with no
    /// server binding falls back to its own local profile.
    var viewerUserId: String {
        syncManager.session?.remoteUserId ?? userId
    }

    /// Subject scopes the viewer owns, whatever their audience: private rows of
    /// the viewer and its own public rows both belong to "mine".
    var mySubjects: [SubjectSummary] {
        subjects.filter { $0.ownerUserId == viewerUserId }
    }

    /// Subject scopes every account may read, which are not the viewer's own.
    var publicSubjects: [SubjectSummary] {
        subjects.filter {
            $0.visibility == .public && $0.ownerUserId != viewerUserId
        }
    }

    /// Stable identity of one subject scope. Subject names repeat across the
    /// "mine" and "public" sections, so a list keyed by name would collide.
    nonisolated static func subjectScopeID(_ summary: SubjectSummary) -> String {
        let visibility: String = switch summary.visibility {
        case .private: "private"
        case .public: "public"
        case nil: "any"
        }
        return "\(summary.subject)|\(visibility)|\(summary.ownerUserId ?? "-")"
    }

    /// Subjects of the selected folder and its descendants, or every subject when
    /// no folder is selected. A folder with no subjects scopes to nothing, so it
    /// behaves like no filter instead of building empty sessions.
    var selectedGroupSubjects: [String]? {
        guard let selectedGroupId else { return nil }
        let resolved = resolvedSubjects(forGroupId: selectedGroupId)
        return resolved.isEmpty ? nil : resolved
    }

    var activeGroupNode: SubjectGroupNode? {
        guard let selectedGroupId else { return nil }
        return groupNode(id: selectedGroupId)
    }

    func groupNode(id: String) -> SubjectGroupNode? {
        SubjectGroupTree.flatten(SubjectGroupTree.build(subjectGroups))
            .first { $0.id == id }
    }

    /// The library filter in effect: an explicitly chosen subject wins over a folder.
    private var effectiveSubjects: Set<String>? {
        if let selectedSubject { return [selectedSubject] }
        return selectedGroupSubjects.map(Set.init)
    }

    var filteredNotes: [Note] {
        guard let effectiveSubjects else { return notes }
        return notes.filter { effectiveSubjects.contains($0.subject) }
    }

    var filteredCards: [KnowledgeCard] {
        guard let effectiveSubjects else { return knowledgeCards }
        return knowledgeCards.filter { effectiveSubjects.contains($0.subject) }
    }

    func resolvedSubjects(forGroupId groupId: String) -> [String] {
        let nodes = SubjectGroupTree.flatten(SubjectGroupTree.build(subjectGroups))
        return nodes.first { $0.id == groupId }?.resolvedSubjects ?? []
    }

    func refreshAll() {
        blobPathCache.removeAll()
        do {
            let viewer = viewerUserId
            subjects = try database.subjectsFor(viewerId: viewer)
            subjectGroups = try database.subjectGroupsFor(viewerId: viewer)
            notes = try database.notesFor(viewerId: viewer, subject: nil, limit: 500)
            knowledgeCards = try database.knowledgeCardsFor(viewerId: viewer, subject: nil, limit: 1000)
            examSets = try database.examSetsFor(viewerId: viewer, subject: nil, limit: 500)
            dueQuestions = try database.dueQuestionsForViewer(
                viewerId: viewer,
                userId: userId,
                now: StudyTimestamp.rfc3339(),
                newCardLimit: 50,
                limit: 200
            )
            let report = try database.weaknessReport(userId: userId, limit: 50)
            weaknessReport = report

            var scheduled = 0
            var attempts = 0
            var seenQuestionIds = Set<String>()
            for summary in examSets {
                let cards = (try? database.questionCardsFor(
                    viewerId: viewer,
                    examSetId: summary.examSet.id,
                    limit: 500
                )) ?? []
                for q in cards {
                    seenQuestionIds.insert(q.id)
                }
            }
            for q in report.questions {
                seenQuestionIds.insert(q.questionId)
                attempts += Int(q.attempts)
            }
            for qid in seenQuestionIds {
                if let sched = try? database.scheduling(userId: userId, cardId: qid), sched.reps > 0 {
                    scheduled += 1
                }
            }
            if attempts == 0 && scheduled > 0 {
                attempts = scheduled
            }
            scheduledCardCount = scheduled
            totalAttemptCount = attempts
        } catch {
            importErrorMessage = error.localizedDescription
        }
    }

    func importBundle(from url: URL, l10n: LocalizationManager) {
        importErrorMessage = nil
        importBannerMessage = nil

        let didAccess = url.startAccessingSecurityScopedResource()
        defer {
            if didAccess {
                url.stopAccessingSecurityScopedResource()
            }
        }

        do {
            let summary = try database.importBundle(bundlePath: url.path)
            MediaAssetCache.shared.clear()
            refreshAll()
            importBannerMessage = l10n.t("import.successSummary", Int(summary.applied), Int(summary.blobsWritten))
        } catch {
            importErrorMessage = error.localizedDescription
        }
    }

    func importBundleAtPath(_ path: String, l10n: LocalizationManager) {
        importBundle(from: URL(fileURLWithPath: path), l10n: l10n)
    }

    func resolveBlobURL(for resourceId: String) -> URL? {
        if let cached = blobPathCache[resourceId] {
            return cached
        }
        guard let path = try? database.resourceBlobPath(resourceId: resourceId) else {
            return nil
        }
        let url = URL(fileURLWithPath: path)
        blobPathCache[resourceId] = url
        return url
    }

    func loadNoteOutline(noteId: String) throws -> [NoteOutlineNode] {
        try database.noteOutline(noteId: noteId)
    }

    func loadKnowledgeCard(id: String) -> KnowledgeCard? {
        try? database.knowledgeCard(id: id)
    }

    func loadQuestionCard(id: String) -> QuestionCard? {
        try? database.questionCard(id: id)
    }

    func saveUserCardMeta(
        cardId: String,
        starred: Bool,
        personalTags: [String],
        personalNote: String?
    ) {
        _ = try? database.saveUserCardMeta(
            userId: userId,
            cardId: cardId,
            starred: starred,
            personalTags: personalTags,
            personalNote: personalNote
        )
        syncManager.notifyLocalStudyChange()
    }

    func handleIncomingURL(_ url: URL) {
        if let target = DeepLinkParser.parse(url) {
            pendingDeepLink = target
        }
    }

    func consumePendingDeepLink() -> DeepLinkTarget? {
        defer { pendingDeepLink = nil }
        return pendingDeepLink
    }

    func loadNeighbors(cardId: String) -> [GraphNeighbor] {
        (try? database.neighbors(endpoint: .card(id: cardId), depth: 1)) ?? []
    }

    func loadAnchor(id: String) -> Anchor? {
        try? database.anchor(anchorId: id)
    }

    func loadResource(id: String) -> Resource? {
        try? database.resource(resourceId: id)
    }

    func loadQuestionGroup(id: String) -> QuestionGroup? {
        try? database.questionGroup(id: id)
    }

    func searchLibrary(query: String) -> [SearchHit] {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return [] }
        return (try? database.search(query: trimmed, limit: 50)) ?? []
    }

    func startDailyDue(
        questionLimit: UInt32 = 20,
        newCardLimit: UInt32 = 10,
        affectsScheduling: Bool = true
    ) throws -> Bool {
        let options = BuildOptions(
            questionLimit: questionLimit,
            newCardLimit: newCardLimit,
            totalTimeSecs: nil,
            secondsPerQuestion: 30,
            affectsScheduling: affectsScheduling,
            pinRadius: 0.06,
            pinAspectRatio: nil,
            subjects: selectedGroupSubjects
        )
        // The viewer build keeps another account's private questions out of the
        // queue on a device that synced a shared library.
        let session = try database.createViewerDailyDueSession(
            viewerId: viewerUserId,
            userId: userId,
            now: StudyTimestamp.rfc3339(),
            options: options
        )
        return launch(
            session: session,
            mode: .dailyDue,
            secondsPerQuestion: nil,
            totalTimeSecs: nil,
            title: nil
        )
    }

    /// Reviews the questions of one subject section the viewer may read.
    ///
    /// The same subject name may exist in "mine" and in "public"; the viewer
    /// build selects only public rows and the viewer's own rows, so a paper
    /// started from either section never pulls in another account's private
    /// questions. Attempts are committed under the local profile and uploaded
    /// under the bound server account, so the result syncs back.
    func startSubjectExam(
        subjects: [String],
        title: String?,
        totalTimeSecs: UInt32? = nil,
        questionLimit: UInt32 = 200,
        affectsScheduling: Bool = true
    ) throws -> Bool {
        let trimmed = subjects.filter { !$0.trimmingCharacters(in: .whitespaces).isEmpty }
        guard !trimmed.isEmpty else { return false }
        let options = BuildOptions(
            questionLimit: questionLimit,
            newCardLimit: 20,
            totalTimeSecs: totalTimeSecs,
            secondsPerQuestion: 30,
            affectsScheduling: affectsScheduling,
            pinRadius: 0.06,
            pinAspectRatio: nil,
            subjects: trimmed
        )
        let session = try database.createViewerSubjectExamSession(
            viewerId: viewerUserId,
            subjects: trimmed,
            options: options
        )
        return launch(
            session: session,
            mode: .fullExam,
            secondsPerQuestion: nil,
            totalTimeSecs: totalTimeSecs.map(Int.init),
            title: title ?? trimmed.joined(separator: ", ")
        )
    }

    /// Reviews one subject folder: every published question of the folder and of
    /// its descendants, ordered by subject, exam set and question number.
    func startSubjectGroupExam(
        groupId: String,
        totalTimeSecs: UInt32? = nil,
        questionLimit: UInt32 = 200,
        affectsScheduling: Bool = true
    ) throws -> Bool {
        let subjects = resolvedSubjects(forGroupId: groupId)
        guard !subjects.isEmpty else { return false }
        let options = BuildOptions(
            questionLimit: questionLimit,
            newCardLimit: 20,
            totalTimeSecs: totalTimeSecs,
            secondsPerQuestion: 30,
            affectsScheduling: affectsScheduling,
            pinRadius: 0.06,
            pinAspectRatio: nil,
            subjects: subjects
        )
        let session = try database.createViewerSubjectExamSession(
            viewerId: viewerUserId,
            subjects: subjects,
            options: options
        )
        let groupName = groupNode(id: groupId)?.name ?? groupId
        return launch(
            session: session,
            mode: .fullExam,
            secondsPerQuestion: nil,
            totalTimeSecs: totalTimeSecs.map(Int.init),
            title: groupName
        )
    }

    // MARK: - Nested subject folders

    func createSubjectGroup(parentId: String?, name: String, subjects: [String]) throws -> SubjectGroup {
        let nextOrder = Int32(subjectGroups.count)
        let created = try database.createSubjectGroup(
            parentId: parentId,
            name: name,
            subjects: subjects,
            sortOrder: nextOrder
        )
        subjectGroups = try database.subjectGroupsFor(viewerId: viewerUserId)
        return created
    }

    func updateSubjectGroup(
        id: String,
        parentId: String?,
        name: String,
        subjects: [String],
        sortOrder: Int32? = nil
    ) throws {
        let order = sortOrder
            ?? subjectGroups.first { $0.id == id }?.sortOrder
            ?? 0
        _ = try database.updateSubjectGroup(
            id: id,
            parentId: parentId,
            name: name,
            subjects: subjects,
            sortOrder: order
        )
        subjectGroups = try database.subjectGroupsFor(viewerId: viewerUserId)
    }

    func deleteSubjectGroup(id: String) throws {
        _ = try database.deleteSubjectGroup(id: id)
        subjectGroups = try database.subjectGroupsFor(viewerId: viewerUserId)
        if let selectedGroupId, !subjectGroups.contains(where: { $0.id == selectedGroupId }) {
            self.selectedGroupId = nil
        }
    }

    func startFullExam(
        examSetId: String,
        totalTimeSecs: UInt32?,
        affectsScheduling: Bool = true
    ) throws -> Bool {
        let options = BuildOptions(
            questionLimit: 200,
            newCardLimit: 20,
            totalTimeSecs: totalTimeSecs,
            secondsPerQuestion: 30,
            affectsScheduling: affectsScheduling,
            pinRadius: 0.06,
            pinAspectRatio: nil,
            subjects: nil
        )
        let session = try database.createFullExamSession(examSetId: examSetId, options: options)
        return launch(
            session: session,
            mode: .fullExam,
            secondsPerQuestion: nil,
            totalTimeSecs: totalTimeSecs.map(Int.init),
            title: examSets.first { $0.examSet.id == examSetId }?.examSet.title
        )
    }

    func startTopicDrill(
        cardIds: [String],
        questionLimit: UInt32 = 30,
        affectsScheduling: Bool = true,
        title: String? = nil
    ) throws -> Bool {
        let options = BuildOptions(
            questionLimit: questionLimit,
            newCardLimit: 20,
            totalTimeSecs: nil,
            secondsPerQuestion: 30,
            affectsScheduling: affectsScheduling,
            pinRadius: 0.06,
            pinAspectRatio: nil,
            subjects: nil
        )
        let session = try database.createTopicDrillSession(cardIds: cardIds, options: options)
        return launch(
            session: session,
            mode: .topicDrill,
            secondsPerQuestion: nil,
            totalTimeSecs: nil,
            title: title
        )
    }

    func startPracticalExam(
        questionIds: [String] = [],
        secondsPerQuestion: UInt32 = 30,
        pinRadius: Double = 0.06,
        questionLimit: UInt32 = 30,
        affectsScheduling: Bool = true
    ) throws -> Bool {
        let clampedSeconds = min(300, max(1, secondsPerQuestion))
        let options = BuildOptions(
            questionLimit: questionLimit,
            newCardLimit: 20,
            totalTimeSecs: nil,
            secondsPerQuestion: clampedSeconds,
            affectsScheduling: affectsScheduling,
            pinRadius: pinRadius,
            pinAspectRatio: nil,
            subjects: selectedGroupSubjects
        )
        let session = try database.createPracticalExamSession(questionIds: questionIds, options: options)
        return launch(
            session: session,
            mode: .practicalExam,
            secondsPerQuestion: Int(clampedSeconds),
            totalTimeSecs: nil,
            title: nil
        )
    }

    func startWeaknessDrill(
        questionLimit: UInt32 = 20,
        affectsScheduling: Bool = true
    ) throws -> Bool {
        let options = BuildOptions(
            questionLimit: questionLimit,
            newCardLimit: 20,
            totalTimeSecs: nil,
            secondsPerQuestion: 30,
            affectsScheduling: affectsScheduling,
            pinRadius: 0.06,
            pinAspectRatio: nil,
            subjects: selectedGroupSubjects
        )
        let session = try database.createWeaknessDrillSession(userId: userId, options: options)
        return launch(
            session: session,
            mode: .weaknessDrill,
            secondsPerQuestion: nil,
            totalTimeSecs: nil,
            title: nil
        )
    }

    private func launch(
        session: QuizSessionHandle,
        mode: SessionMode,
        secondsPerQuestion: Int?,
        totalTimeSecs: Int?,
        title: String?
    ) -> Bool {
        guard let questions = try? session.questions(), !questions.isEmpty else {
            return false
        }
        try? session.start(now: StudyTimestamp.rfc3339())
        pendingSessionLaunch = ActiveQuizLaunch(
            session: session,
            mode: mode,
            secondsPerQuestion: secondsPerQuestion,
            totalTimeSecs: totalTimeSecs,
            title: title
        )
        return true
    }

    func consumeSessionLaunch() -> ActiveQuizLaunch? {
        defer { pendingSessionLaunch = nil }
        return pendingSessionLaunch
    }

    /// Called when a session tab goes away: refresh the library and report the new
    /// attempts so the sync queue keeps them.
    func sessionTabClosed() {
        refreshAll()
        syncManager.notifyLocalStudyChange()
    }
}
