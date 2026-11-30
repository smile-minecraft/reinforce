import Foundation
import Observation
import SwiftUI

struct QuizReviewEntry: Identifiable {
    let id = UUID()
    let index: Int
    let question: QuestionCard
    let submission: AnswerSubmission
    let confidence: Confidence
    var errorTags: [String]
    var grading: GradingOutcome?
}

struct ImmediateFeedback {
    let question: QuestionCard
    let submission: AnswerSubmission
    let grading: GradingOutcome
    let timedOut: Bool
}

struct CompletedQuizSummary {
    let score: Score
    let attemptsWritten: UInt32
    let entries: [QuizReviewEntry]
}

/// Draft answer for one question of the session order.
struct QuestionDraft: Equatable {
    var selectedKeys: [String] = []
    var textAnswer: String = ""
    var pinClicks: [PinClick] = []
}

enum QuestionUnitState {
    case open
    case answered
    case correct
    case wrong

    var iconName: String {
        switch self {
        case .open: return "circle"
        case .answered: return "circle.dotted"
        case .correct: return "checkmark.circle"
        case .wrong: return "xmark.circle"
        }
    }
}

/// Session runner state.
///
/// The session is answered per *unit*: a vignette and the questions sharing it are
/// shown together, every question of the unit is stored with one submit, and the
/// right-hand list switches units freely instead of walking a forced order.
@MainActor
@Observable
final class QuizSessionViewModel {
    let session: QuizSessionHandle
    let database: LocalDatabase
    let userId: String
    let mode: SessionMode
    let perQuestionLimitSecs: Int?
    let totalExamLimitSecs: Int?
    let title: String?
    private let nowProvider: () -> Date

    var questions: [QuestionCard] = []
    private(set) var units: [QuestionUnit] = []
    var state: SessionState = .notStarted
    var currentQuestion: QuestionCard? = nil
    var activeUnitIndex: Int = 0

    // Draft answers keyed by session index.
    private var drafts: [Int: QuestionDraft] = [:]
    private var feedbacks: [Int: ImmediateFeedback] = [:]

    /// Confidence and error tags apply to the whole unit on submit.
    var confidence5: Confidence5 = .certain
    var errorTags: [String] = []

    // Flow state
    var deferredNoticeVisible: Bool = false
    var actionError: String? = nil
    var history: [QuizReviewEntry] = []
    var summary: CompletedQuizSummary? = nil

    // Timer & pause state
    var questionRemainingSecs: Double
    var totalRemainingSecs: Double
    var pausedForReview: Bool = false
    var pausedByBackground: Bool = false

    private(set) var answeredIndices: Set<Int> = []
    private var questionGroups: [String: QuestionGroup] = [:]
    private var examSets: [String: ExamSet] = [:]

    private var timerTask: Task<Void, Never>?
    private var lastFrameDate: Date?

    init(
        session: QuizSessionHandle,
        database: LocalDatabase,
        userId: String,
        mode: SessionMode,
        secondsPerQuestion: Int?,
        totalTimeSecs: Int?,
        title: String? = nil,
        nowProvider: @escaping () -> Date = Date.init,
        autoStartTimer: Bool = true
    ) {
        self.session = session
        self.database = database
        self.userId = userId
        self.mode = mode
        self.title = title
        self.perQuestionLimitSecs = mode == .practicalExam ? (secondsPerQuestion ?? 30) : nil
        self.totalExamLimitSecs = mode == .fullExam ? totalTimeSecs : nil
        self.questionRemainingSecs = Double(mode == .practicalExam ? (secondsPerQuestion ?? 30) : 30)
        self.totalRemainingSecs = Double(totalTimeSecs ?? 0)
        self.nowProvider = nowProvider
        self.lastFrameDate = nowProvider()

        syncFromSession()
        if autoStartTimer {
            startTimerLoopIfNeeded()
        }
    }

    var isPractical: Bool { mode == .practicalExam }
    var isFullExam: Bool { mode == .fullExam }
    var isTimedMode: Bool { perQuestionLimitSecs != nil || totalExamLimitSecs != nil }

    var isPausedByUserOrBackground: Bool {
        if case .paused = state, !pausedForReview {
            return true
        }
        return false
    }

    var isExpired: Bool {
        if case .expired = state { return true }
        return false
    }

    var isSubmitted: Bool {
        if case .submitted = state { return true }
        return false
    }

    var currentIndex: Int {
        switch state {
        case .inProgress(let index), .paused(let index), .expired(let index):
            return Int(index)
        case .submitted:
            return questions.count
        case .notStarted:
            return 0
        }
    }

    var currentUnit: QuestionUnit? {
        guard units.indices.contains(activeUnitIndex) else { return nil }
        return units[activeUnitIndex]
    }

    var currentUnitItems: [QuestionUnitItem] {
        currentUnit?.items ?? []
    }

    /// The question whose canvas and per-question state the runner shows.
    var activeQuestion: QuestionCard? {
        feedback(at: currentIndex)?.question ?? currentQuestion ?? currentUnitItems.first?.question
    }

    var displayIndex: Int {
        currentUnit?.firstIndex ?? currentIndex
    }

    var progressFraction: Double {
        guard !questions.isEmpty else { return 1.0 }
        return min(1.0, max(0.0, Double(answeredIndices.count) / Double(questions.count)))
    }

    var answeredCount: Int {
        answeredIndices.count
    }

    var totalQuestionCount: Int { questions.count }

    var hasPrevUnit: Bool { activeUnitIndex > 0 }
    var hasNextUnit: Bool { activeUnitIndex + 1 < units.count }

    var practicalMedia: PracticalMediaInfo? {
        guard let q = activeQuestion else { return nil }
        return ContentBlock.decodeArray(from: q.stemBlocksJson).practicalMedia
    }

    var requiredPinNos: [Int] {
        guard let q = activeQuestion, q.questionType == .pinLocate else { return [] }
        let answerNos = q.answer.compactMap { Int($0.trimmingCharacters(in: .whitespaces)) }
        if !answerNos.isEmpty { return answerNos }
        let stemNos = practicalMedia?.pins.map(\.no) ?? []
        return stemNos.isEmpty ? [1] : stemNos
    }

    var nextUnplacedPinNo: Int? {
        let placed = currentDraft.pinClicks
        for no in requiredPinNos {
            if !placed.contains(where: { Int($0.no) == no }) {
                return no
            }
        }
        return requiredPinNos.last
    }

    var currentDraft: QuestionDraft {
        drafts[currentIndex] ?? QuestionDraft()
    }

    var isTimerWarning: Bool {
        if perQuestionLimitSecs != nil && questionRemainingSecs <= 5 { return true }
        if totalExamLimitSecs != nil && totalRemainingSecs <= 60 { return true }
        return false
    }

    // MARK: - Drafts

    func draft(at index: Int) -> QuestionDraft {
        drafts[index] ?? QuestionDraft()
    }

    func selectedKeys(at index: Int) -> [String] {
        draft(at: index).selectedKeys
    }

    func textAnswer(at index: Int) -> String {
        draft(at: index).textAnswer
    }

    func setTextAnswer(_ value: String, at index: Int) {
        var draft = draft(at: index)
        draft.textAnswer = value
        drafts[index] = draft
    }

    func toggleOption(_ key: String, at index: Int) {
        guard feedback(at: index) == nil, let question = questions[safe: index] else { return }
        var draft = draft(at: index)
        if question.questionType == .singleChoice {
            draft.selectedKeys = [key]
        } else if let existing = draft.selectedKeys.firstIndex(of: key) {
            draft.selectedKeys.remove(at: existing)
        } else {
            draft.selectedKeys.append(key)
        }
        drafts[index] = draft
    }

    func placePin(at point: NormalizedPoint) {
        guard feedback(at: currentIndex) == nil, let target = nextUnplacedPinNo else { return }
        var draft = draft(at: currentIndex)
        draft.pinClicks.removeAll { Int($0.no) == target }
        draft.pinClicks.append(PinClick(no: UInt32(target), point: point))
        drafts[currentIndex] = draft
    }

    func clearPins() {
        var draft = draft(at: currentIndex)
        draft.pinClicks.removeAll()
        drafts[currentIndex] = draft
    }

    func submission(at index: Int) -> AnswerSubmission? {
        guard let question = questions[safe: index] else { return nil }
        let draft = draft(at: index)
        if question.gradingMode == .voided {
            if !question.options.isEmpty {
                return .keys(values: draft.selectedKeys.isEmpty ? [question.options[0].key] : draft.selectedKeys)
            }
            let trimmed = draft.textAnswer.trimmingCharacters(in: .whitespacesAndNewlines)
            return .text(value: trimmed.isEmpty ? "-" : trimmed)
        }

        switch question.questionType {
        case .singleChoice, .multipleChoice:
            return draft.selectedKeys.isEmpty ? nil : .keys(values: draft.selectedKeys)
        case .pinLocate:
            return draft.pinClicks.isEmpty ? nil : .pinClicks(clicks: draft.pinClicks)
        case .shortAnswer, .vocab, .imageQa, .imageOcclusion, .pinIdentify:
            let trimmed = draft.textAnswer.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : .text(value: trimmed)
        }
    }

    func canSubmit(index: Int) -> Bool {
        feedback(at: index) == nil && submission(at: index) != nil
    }

    /// A unit is submittable once every question in it has a draft answer.
    var canSubmitActiveUnit: Bool {
        guard feedback == nil else { return false }
        guard case .inProgress = state else { return false }
        guard !currentUnitItems.isEmpty else { return false }
        return currentUnitItems.allSatisfy { canSubmit(index: $0.sessionIndex) }
    }

    var feedback: ImmediateFeedback? {
        feedback(at: currentIndex)
    }

    func feedback(at index: Int) -> ImmediateFeedback? {
        feedbacks[index]
    }

    func isAnswered(_ unit: QuestionUnit) -> Bool {
        unit.items.allSatisfy { answeredIndices.contains($0.sessionIndex) }
    }

    func unitState(_ unit: QuestionUnit) -> QuestionUnitState {
        let graded = unit.items.compactMap { feedbacks[$0.sessionIndex] }
        if graded.count == unit.items.count, !graded.isEmpty {
            let anyWrong = graded.contains { !$0.grading.voided && !$0.grading.isCorrect }
            if anyWrong { return .wrong }
            let allSettled = graded.allSatisfy { $0.grading.isCorrect || $0.grading.voided }
            return allSettled ? .correct : .wrong
        }
        if !graded.isEmpty { return .answered }
        if isAnswered(unit) { return .answered }
        return .open
    }

    // MARK: - Session sync

    func stopTimer() {
        timerTask?.cancel()
        timerTask = nil
        lastFrameDate = nil
    }

    /// Restarts the countdown after the tab came back to the front. A session that
    /// was paused by the learner or by the background stays paused.
    func ensureTimerRunning() {
        guard timerTask == nil else { return }
        startTimerLoopIfNeeded()
    }

    func syncFromSession() {
        questions = (try? session.questions()) ?? []
        state = (try? session.state()) ?? .submitted
        currentQuestion = try? session.currentQuestion()
        answeredIndices = Set((try? session.answers())?.map { Int($0.index) } ?? [])

        var groups: [String: QuestionGroup] = [:]
        var sets: [String: ExamSet] = [:]
        for question in questions {
            if let groupId = question.questionGroupId, groups[groupId] == nil,
               let group = try? database.questionGroup(id: groupId) {
                groups[groupId] = group
            }
            if let examSetId = question.examSetId, sets[examSetId] == nil,
               let examSet = try? database.examSet(id: examSetId) {
                sets[examSetId] = examSet
            }
        }
        questionGroups = groups
        examSets = sets

        units = QuestionUnits.build(questions: questions, groups: groups, examSets: sets)
        if !units.isEmpty {
            activeUnitIndex = QuestionUnits.unitIndex(forSessionIndex: currentIndex, in: units)
        } else {
            activeUnitIndex = 0
        }
    }

    // MARK: - Navigation

    func selectUnit(_ index: Int) {
        guard units.indices.contains(index) else { return }
        guard !isSubmitted else { return }
        if pausedForReview {
            pausedForReview = false
            try? session.resume(now: StudyTimestamp.rfc3339(nowProvider()))
        }
        actionError = nil
        let target = units[index]
        // Resume changed the session state after the last sync, so read it again
        // before deciding whether the index still has to move.
        let liveState = (try? session.state()) ?? state
        let liveIndex: Int = {
            switch liveState {
            case .inProgress(let i), .paused(let i), .expired(let i): return Int(i)
            case .submitted: return questions.count
            case .notStarted: return 0
            }
        }()
        switch liveState {
        case .inProgress, .paused:
            if target.firstIndex != liveIndex {
                do {
                    _ = try session.selectIndex(
                        index: UInt32(target.firstIndex),
                        now: StudyTimestamp.rfc3339(nowProvider())
                    )
                } catch {
                    actionError = error.localizedDescription
                    return
                }
            }
        default:
            break
        }
        activeUnitIndex = index
        if let limit = perQuestionLimitSecs, feedbacks[target.firstIndex] == nil {
            questionRemainingSecs = Double(limit)
        }
        syncFromSession()
        startTimerLoopIfNeeded()
    }

    func goToNextUnit() {
        guard !isSubmitted else { return }
        if hasNextUnit {
            selectUnit(activeUnitIndex + 1)
        } else {
            finishAndCommit()
        }
    }

    func goToPreviousUnit() {
        guard hasPrevUnit else { return }
        selectUnit(activeUnitIndex - 1)
    }

    // MARK: - Timers

    func handleScenePhaseChange(_ phase: ScenePhase) {
        guard isTimedMode, summary == nil else { return }
        switch phase {
        case .inactive, .background:
            if case .inProgress = state, feedback == nil {
                pausedByBackground = true
                stopTimer()
                try? session.pause(now: StudyTimestamp.rfc3339(nowProvider()))
                syncFromSession()
            }
        case .active:
            // Keep paused so user sees exact preserved countdown and resumes intentionally.
            break
        @unknown default:
            break
        }
    }

    func pauseManually() {
        guard case .inProgress = state, feedback == nil else { return }
        pausedByBackground = false
        stopTimer()
        do {
            try session.pause(now: StudyTimestamp.rfc3339(nowProvider()))
            syncFromSession()
        } catch {
            actionError = error.localizedDescription
        }
    }

    func resumeSession() {
        guard case .paused = state else { return }
        pausedByBackground = false
        pausedForReview = false
        do {
            try session.resume(now: StudyTimestamp.rfc3339(nowProvider()))
            syncFromSession()
            startTimerLoopIfNeeded()
        } catch {
            actionError = error.localizedDescription
        }
    }

    // MARK: - Answering

    func submitActiveUnit() {
        guard case .inProgress = state else { return }
        let items = currentUnitItems
        guard !items.isEmpty else { return }

        var submissions: [Int: AnswerSubmission] = [:]
        for item in items {
            if let submission = submission(at: item.sessionIndex) {
                submissions[item.sessionIndex] = submission
            }
        }
        guard !submissions.isEmpty else { return }

        actionError = nil
        let nowStr = StudyTimestamp.rfc3339(nowProvider())
        let confidence = confidence5.core
        let impliedTag = confidence5.impliedErrorTag
        var tags = errorTags
        if let impliedTag, !tags.contains(impliedTag) {
            tags.append(impliedTag)
        }

        do {
            var gradedNow: [Int: GradingOutcome] = [:]
            for item in items {
                guard let submission = submissions[item.sessionIndex] else { continue }
                let answer = QuizAnswer(
                    submission: submission,
                    confidence: confidence,
                    errorTags: tags
                )
                let grading = try session.submitAnswerAt(
                    index: UInt32(item.sessionIndex),
                    answer: answer,
                    now: nowStr
                )
                recordHistory(
                    index: item.sessionIndex,
                    question: item.question,
                    submission: submission,
                    confidence: confidence,
                    errorTags: tags,
                    grading: grading
                )
                if let grading {
                    gradedNow[item.sessionIndex] = grading
                    feedbacks[item.sessionIndex] = ImmediateFeedback(
                        question: item.question,
                        submission: submission,
                        grading: grading,
                        timedOut: false
                    )
                }
            }

            syncFromSession()

            if gradedNow.isEmpty {
                // Deferred grading: nothing to review until the exam is finished.
                deferredNoticeVisible = true
                Task { @MainActor in
                    try? await Task.sleep(for: .milliseconds(1200))
                    deferredNoticeVisible = false
                }
                if hasNextUnit {
                    selectUnit(activeUnitIndex + 1)
                }
            } else if isPractical, case .inProgress = state {
                pausedForReview = true
                stopTimer()
                try? session.pause(now: nowStr)
                syncFromSession()
            }
        } catch {
            actionError = error.localizedDescription
        }
    }

    func finishAndCommit() {
        stopTimer()
        actionError = nil
        let nowStr = StudyTimestamp.rfc3339(nowProvider())
        do {
            let graded = try session.finish(now: nowStr)
            let written = try database.commitSession(session: session, userId: userId, now: nowStr)
            let score = try session.score()

            // Merge deferred grading outcomes into review history.
            var updatedHistory = history
            for i in updatedHistory.indices {
                if updatedHistory[i].grading == nil,
                   let match = graded.first(where: { $0.questionId == updatedHistory[i].question.id }) {
                    updatedHistory[i].grading = GradingOutcome(
                        isCorrect: match.isCorrect,
                        scoreable: match.scoreable,
                        voided: match.voided,
                        affectsScheduling: true,
                        note: match.note
                    )
                }
            }
            history = updatedHistory
            feedbacks.removeAll()
            syncFromSession()
            summary = CompletedQuizSummary(score: score, attemptsWritten: written, entries: updatedHistory)
        } catch {
            actionError = error.localizedDescription
        }
    }

    func tickOnce(at date: Date? = nil) {
        guard isTimedMode, case .inProgress = state, summary == nil else {
            return
        }
        let now = date ?? nowProvider()
        let dt: Double
        if let last = lastFrameDate {
            dt = max(0, now.timeIntervalSince(last))
        } else {
            dt = 0
        }
        lastFrameDate = now

        if perQuestionLimitSecs != nil {
            questionRemainingSecs = max(0, questionRemainingSecs - dt)
        }
        if totalExamLimitSecs != nil {
            totalRemainingSecs = max(0, totalRemainingSecs - dt)
        }

        let nowStr = StudyTimestamp.rfc3339(now)
        let timedOutQuestion = currentQuestion
        let timedOutIndex = currentIndex

        guard let outcome = try? session.tick(now: nowStr) else { return }
        switch outcome {
        case .none:
            break
        case .questionTimedOut(let graded):
            stopTimer()
            if let q = timedOutQuestion {
                let outcomeModel = GradingOutcome(
                    isCorrect: graded.isCorrect,
                    scoreable: graded.scoreable,
                    voided: graded.voided,
                    affectsScheduling: true,
                    note: graded.note
                )
                recordHistory(
                    index: timedOutIndex,
                    question: q,
                    submission: .timedOut,
                    confidence: .guessed,
                    errorTags: ["time_pressure"],
                    grading: outcomeModel
                )
                feedbacks[timedOutIndex] = ImmediateFeedback(
                    question: q,
                    submission: .timedOut,
                    grading: outcomeModel,
                    timedOut: true
                )
                if isPractical, case .inProgress = state {
                    pausedForReview = true
                    try? session.pause(now: nowStr)
                }
                syncFromSession()
            }
        case .sessionExpired:
            stopTimer()
            syncFromSession()
        }
    }

    // MARK: - Helpers

    func modeTitle(_ l10n: LocalizationManager) -> String {
        if let title, !title.isEmpty { return title }
        switch mode {
        case .dailyDue: return l10n.t("study.modes.daily_due.name")
        case .fullExam: return l10n.t("study.modes.full_exam.name")
        case .topicDrill: return l10n.t("study.modes.topic_drill.name")
        case .practicalExam: return l10n.t("study.modes.practical_exam.name")
        case .weaknessDrill: return l10n.t("study.modes.weakness_drill.name")
        }
    }

    private func recordHistory(
        index: Int,
        question: QuestionCard,
        submission: AnswerSubmission,
        confidence: Confidence,
        errorTags: [String],
        grading: GradingOutcome?
    ) {
        let entry = QuizReviewEntry(
            index: index,
            question: question,
            submission: submission,
            confidence: confidence,
            errorTags: errorTags,
            grading: grading
        )
        if let existing = history.firstIndex(where: { $0.index == index }) {
            history[existing] = entry
        } else {
            history.append(entry)
        }
        history.sort { $0.index < $1.index }
    }

    private func startTimerLoopIfNeeded() {
        stopTimer()
        guard isTimedMode, case .inProgress = state, feedback == nil, summary == nil else {
            return
        }
        lastFrameDate = nowProvider()
        timerTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(250))
                guard !Task.isCancelled, let self else { break }
                self.tickOnce()
            }
        }
    }

    static func formatTimer(_ seconds: Double) -> String {
        let clamped = max(0, Int(ceil(seconds)))
        let mins = clamped / 60
        let secs = clamped % 60
        return String(format: "%02d:%02d", mins, secs)
    }
}

private extension Array {
    subscript(safe index: Int) -> Element? {
        indices.contains(index) ? self[index] : nil
    }
}
