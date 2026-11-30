import SwiftUI

/// The session runner inside a workspace tab.
///
/// The whole tab is the page: the active question unit is laid out inline, the
/// footer keeps confidence, paging and submit within thumb reach, and the
/// right-hand pane lists every unit so any question is one tap away.
struct QuizWorkspaceView: View {
    let viewModel: QuizSessionViewModel
    let store: AppStore
    let l10n: LocalizationManager
    let onClose: () -> Void

    @Environment(\.scenePhase) private var scenePhase
    @State private var activeAnchor: AnchorSheetItem?
    @FocusState private var focusedIndex: Int?

    var body: some View {
        Group {
            if let summary = viewModel.summary {
                QuizSummaryView(
                    summary: summary,
                    store: store,
                    l10n: l10n,
                    onClose: onClose,
                    onOpenAnchor: { activeAnchor = AnchorSheetItem(id: $0) }
                )
            } else {
                VStack(spacing: 0) {
                    runnerHeader
                    runnerBody
                    footer
                }
            }
        }
        .background(ReinforceTheme.canvas)
        .sheet(item: $activeAnchor) { item in
            AnchorViewerSheet(anchorId: item.id, store: store, l10n: l10n)
        }
        .onChange(of: scenePhase) { _, newPhase in
            viewModel.handleScenePhaseChange(newPhase)
        }
        .onChange(of: viewModel.summary != nil) { _, hasSummary in
            if hasSummary {
                store.syncManager.notifyLocalStudyChange()
            }
        }
        .onAppear {
            viewModel.ensureTimerRunning()
        }
        .onDisappear {
            viewModel.stopTimer()
        }
    }

    // MARK: - Header

    private var breadcrumb: String {
        guard let unit = viewModel.currentUnit else {
            return viewModel.modeTitle(l10n)
        }
        var parts: [String] = [unit.subject]
        if let year = unit.examYear {
            parts.append(String(year))
        } else if let examTitle = unit.examTitle {
            parts.append(examTitle)
        }
        let numbers = unit.questionNumbers
        if numbers.count > 1, let first = numbers.first, let last = numbers.last {
            parts.append(l10n.t("workspace.sidebar.questionRange", first, last))
        } else if let first = numbers.first {
            parts.append(l10n.t("workspace.sidebar.questionNumber", first))
        }
        return parts.joined(separator: " / ")
    }

    private var runnerHeader: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(breadcrumb)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(ReinforceTheme.ink)
                        .lineLimit(1)
                    Text(l10n.t("workspace.sidebar.answeredCount", viewModel.answeredCount, viewModel.totalQuestionCount))
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(ReinforceTheme.inkMuted)
                        .accessibilityIdentifier("quiz-progress-label")
                }

                Spacer(minLength: 4)

                if viewModel.perQuestionLimitSecs != nil {
                    timerBadge(seconds: viewModel.questionRemainingSecs)
                } else if viewModel.totalExamLimitSecs != nil {
                    timerBadge(seconds: viewModel.totalRemainingSecs)
                }

                if viewModel.feedback == nil && (!viewModel.isExpired && !viewModel.isSubmitted) {
                    Button {
                        if viewModel.isPausedByUserOrBackground {
                            viewModel.resumeSession()
                        } else {
                            viewModel.pauseManually()
                        }
                    } label: {
                        Image(systemName: viewModel.isPausedByUserOrBackground ? "play.fill" : "pause.fill")
                            .font(.subheadline)
                            .foregroundStyle(ReinforceTheme.ink)
                            .frame(width: 32, height: 32)
                            .background(ReinforceTheme.canvas)
                            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    .stroke(ReinforceTheme.border, lineWidth: 1)
                            )
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(viewModel.isPausedByUserOrBackground ? l10n.t("study.runner.resume") : l10n.t("study.runner.pause"))
                    .accessibilityIdentifier("quiz-pause-resume-button")
                }

                Button {
                    viewModel.finishAndCommit()
                } label: {
                    Label(l10n.t("study.runner.finish"), systemImage: "flag.checkered")
                        .font(.caption.weight(.semibold))
                        .labelStyle(.titleAndIcon)
                        .lineLimit(1)
                        .fixedSize(horizontal: true, vertical: false)
                        .foregroundStyle(ReinforceTheme.accent)
                        .padding(.horizontal, 10)
                        .frame(height: 32)
                        .background(ReinforceTheme.accentSoft)
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("quiz-finish-button")
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .background(ReinforceTheme.surface)

            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    ReinforceTheme.subtle
                    ReinforceTheme.accent
                        .frame(width: geo.size.width * viewModel.progressFraction)
                }
            }
            .frame(height: 3)
        }
    }

    private func timerBadge(seconds: Double) -> some View {
        let warn = viewModel.isTimerWarning
        return HStack(spacing: 4) {
            Image(systemName: "clock")
                .font(.caption.weight(.semibold))
            Text(QuizSessionViewModel.formatTimer(seconds))
                .font(.subheadline.monospacedDigit().weight(.bold))
                .lineLimit(1)
        }
        .fixedSize(horizontal: true, vertical: false)
        .foregroundStyle(warn ? ReinforceTheme.bad : ReinforceTheme.ink)
        .padding(.horizontal, 8)
        .frame(height: 32)
        .background(warn ? ReinforceTheme.badSoft : ReinforceTheme.subtle)
        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .stroke(warn ? ReinforceTheme.bad : ReinforceTheme.border, lineWidth: 1)
        )
        .accessibilityIdentifier("quiz-timer-badge")
    }

    // MARK: - Body

    private var runnerBody: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if viewModel.isFullExam && !viewModel.isSubmitted {
                    notice(
                        text: l10n.t("study.runner.deferredBanner"),
                        fg: ReinforceTheme.accent,
                        bg: ReinforceTheme.accentSoft
                    )
                }

                if viewModel.deferredNoticeVisible {
                    notice(
                        text: l10n.t("study.runner.recorded"),
                        fg: ReinforceTheme.ok,
                        bg: ReinforceTheme.okSoft
                    )
                    .accessibilityIdentifier("quiz-recorded-notice")
                }

                if let err = viewModel.actionError {
                    notice(text: err, fg: ReinforceTheme.bad, bg: ReinforceTheme.badSoft)
                        .accessibilityIdentifier("quiz-action-error")
                }

                if viewModel.isPausedByUserOrBackground {
                    pausedCard
                } else if viewModel.isExpired {
                    expiredCard
                } else if viewModel.isSubmitted && viewModel.feedback == nil {
                    submittedReadyCard
                } else {
                    unitStage
                }
            }
            .padding()
            .frame(maxWidth: 880, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
    }

    @ViewBuilder
    private var unitStage: some View {
        if let group = viewModel.currentUnit?.group {
            let groupBlocks = ContentBlock.decodeArray(from: group.sharedStemBlocksJson)
            if !groupBlocks.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    Text(group.title ?? l10n.t("study.runner.sharedStem"))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(ReinforceTheme.accent)
                    ForEach(Array(groupBlocks.enumerated()), id: \.offset) { _, block in
                        BlockRendererView(
                            block: block,
                            resolveBlobURL: { store.resolveBlobURL(for: $0) },
                            l10n: l10n,
                            hidePinTerms: viewModel.feedback == nil
                        )
                    }
                }
                .reinforceCard()
            }
        }

        if let question = viewModel.activeQuestion, showsPracticalCanvas(question) {
            practicalCanvas(question)
        }

        ForEach(viewModel.currentUnitItems) { item in
            questionStage(item)
        }
    }

    private func showsPracticalCanvas(_ question: QuestionCard) -> Bool {
        guard viewModel.currentUnitItems.count == 1 else { return false }
        guard viewModel.practicalMedia != nil else { return false }
        return question.questionType == .pinLocate
            || question.questionType == .pinIdentify
            || question.questionType == .imageQa
    }

    private func practicalCanvas(_ question: QuestionCard) -> some View {
        let media = viewModel.practicalMedia
        let mode: PracticalCanvasMode = {
            switch question.questionType {
            case .pinLocate: return .locate
            case .pinIdentify: return .identify
            default: return .view
            }
        }()
        return PracticalCanvasView(
            baseURL: media.flatMap { store.resolveBlobURL(for: $0.resourceId) },
            overlayURL: media?.overlayResourceId.flatMap { store.resolveBlobURL(for: $0) },
            pins: media?.pins ?? [],
            mode: mode,
            placedClicks: viewModel.currentDraft.pinClicks,
            activePinNo: viewModel.nextUnplacedPinNo,
            revealPins: viewModel.feedback != nil,
            l10n: l10n,
            onPlacePin: { viewModel.placePin(at: $0) }
        )
    }

    @ViewBuilder
    private func questionStage(_ item: QuestionUnitItem) -> some View {
        let question = item.question
        let index = item.sessionIndex
        let stemBlocks = ContentBlock.decodeArray(from: question.stemBlocksJson)
        let showCanvas = showsPracticalCanvas(question)
        let visibleBlocks = stemBlocks.filter { block in
            guard showCanvas else { return true }
            switch block {
            case .interactivePins, .imageOcclusion: return false
            default: return true
            }
        }
        let showHeader = viewModel.currentUnitItems.count > 1

        VStack(alignment: .leading, spacing: 12) {
            if showHeader {
                HStack(spacing: 6) {
                    Text(l10n.t("workspace.sidebar.questionNumber", question.questionNo.map(Int.init) ?? index + 1))
                        .font(.caption.monospacedDigit().weight(.bold))
                        .foregroundStyle(ReinforceTheme.accent)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(ReinforceTheme.accentSoft)
                        .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                    Spacer()
                }
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    badge(questionTypeLabel(question.questionType), fg: ReinforceTheme.inkMuted, bg: ReinforceTheme.subtle)
                    badge(question.subject, fg: ReinforceTheme.inkMuted, bg: ReinforceTheme.subtle)
                    if question.gradingMode == .anyAccepted {
                        badge(l10n.t("study.runner.grading.anyAccepted"), fg: ReinforceTheme.warn, bg: ReinforceTheme.warnSoft)
                    }
                    if question.gradingMode == .voided {
                        badge(l10n.t("study.runner.grading.voided"), fg: ReinforceTheme.inkMuted, bg: ReinforceTheme.subtle)
                    }
                }
            }

            ForEach(Array(visibleBlocks.enumerated()), id: \.offset) { _, block in
                BlockRendererView(
                    block: block,
                    resolveBlobURL: { store.resolveBlobURL(for: $0) },
                    l10n: l10n,
                    hidePinTerms: viewModel.feedback(at: index) == nil
                )
            }

            if !question.options.isEmpty
                && (question.questionType == .singleChoice || question.questionType == .multipleChoice) {
                optionsSection(question, index: index)
            }

            if question.questionType == .pinLocate && viewModel.feedback(at: index) == nil {
                pinPromptBar(index: index)
            }

            if needsTextEntry(question.questionType) {
                textEntrySection(question, index: index)
            }
        }
        .reinforceCard()

        if let fb = viewModel.feedback(at: index) {
            feedbackCard(fb)
        }
    }

    private func needsTextEntry(_ type: QuestionType) -> Bool {
        switch type {
        case .shortAnswer, .vocab, .imageQa, .imageOcclusion, .pinIdentify:
            return true
        default:
            return false
        }
    }

    private func pinPromptBar(index: Int) -> some View {
        let placed = viewModel.draft(at: index).pinClicks
        return HStack {
            Text(
                placed.count >= viewModel.requiredPinNos.count
                    ? l10n.t("study.runner.pinLocateAllPlaced")
                    : l10n.t("study.runner.pinLocatePrompt", viewModel.nextUnplacedPinNo ?? 1)
            )
            .font(.subheadline)
            .foregroundStyle(ReinforceTheme.ink)
            Spacer()
            if !placed.isEmpty {
                Button {
                    viewModel.clearPins()
                } label: {
                    Label(l10n.t("study.runner.pinClear"), systemImage: "arrow.counterclockwise")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(ReinforceTheme.ink)
                        .padding(.horizontal, 10)
                        .frame(minHeight: 36)
                        .background(ReinforceTheme.canvas)
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .stroke(ReinforceTheme.border, lineWidth: 1)
                        )
                }
                .buttonStyle(.plain)
            }
        }
    }

    private func textEntrySection(_ question: QuestionCard, index: Int) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(
                question.questionType == .pinIdentify
                    ? l10n.t("study.runner.pinIdentifyPrompt")
                    : l10n.t("study.runner.typeAnswer")
            )
            .font(.caption.weight(.medium))
            .foregroundStyle(ReinforceTheme.inkMuted)

            TextField(
                l10n.t("study.runner.typeAnswer"),
                text: Binding(
                    get: { viewModel.textAnswer(at: index) },
                    set: { viewModel.setTextAnswer($0, at: index) }
                )
            )
            .textFieldStyle(.plain)
            .disabled(viewModel.feedback(at: index) != nil)
            .focused($focusedIndex, equals: index)
            .padding(12)
            .frame(minHeight: 46)
            .background(ReinforceTheme.canvas)
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .stroke(ReinforceTheme.border, lineWidth: 1)
            )
            .submitLabel(.done)
            .onSubmit {
                if viewModel.canSubmitActiveUnit {
                    viewModel.submitActiveUnit()
                }
            }
            .accessibilityIdentifier("quiz-text-answer-field")
        }
    }

    private func optionsSection(_ question: QuestionCard, index: Int) -> some View {
        let acceptedKeys: Set<String> = {
            var set = Set(question.answer)
            if question.gradingMode == .anyAccepted {
                for group in question.acceptedAnswers {
                    set.formUnion(group)
                }
            }
            return set
        }()
        let selectedKeys = viewModel.selectedKeys(at: index)
        let fb = viewModel.feedback(at: index)

        return VStack(spacing: 10) {
            ForEach(question.options, id: \.key) { opt in
                let isSelected = selectedKeys.contains(opt.key)
                let isCorrectOpt = fb != nil && acceptedKeys.contains(opt.key)
                let isWrongSelected = fb != nil && isSelected
                    && fb?.grading.voided != true && !acceptedKeys.isEmpty && !acceptedKeys.contains(opt.key)

                let borderColor: Color = {
                    if isCorrectOpt { return ReinforceTheme.ok }
                    if isWrongSelected { return ReinforceTheme.bad }
                    if isSelected { return ReinforceTheme.accent }
                    return ReinforceTheme.border
                }()

                let bgColor: Color = {
                    if isCorrectOpt { return ReinforceTheme.okSoft.opacity(0.65) }
                    if isWrongSelected { return ReinforceTheme.badSoft.opacity(0.65) }
                    if isSelected { return ReinforceTheme.accentSoft }
                    return ReinforceTheme.surface
                }()

                VStack(alignment: .leading, spacing: 8) {
                    Button {
                        viewModel.toggleOption(opt.key, at: index)
                    } label: {
                        HStack(alignment: .top, spacing: 12) {
                            Text(opt.key)
                                .font(.caption.monospaced().weight(.bold))
                                .foregroundStyle(isSelected ? .white : ReinforceTheme.inkMuted)
                                .frame(width: 28, height: 28)
                                .background(isSelected ? ReinforceTheme.accent : ReinforceTheme.canvas)
                                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                                        .stroke(isSelected ? ReinforceTheme.accent : ReinforceTheme.border, lineWidth: 1)
                                )

                            Text(opt.content)
                                .font(.body.weight(.medium))
                                .foregroundStyle(ReinforceTheme.ink)
                                .multilineTextAlignment(.leading)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .frame(minHeight: ReinforceTheme.minTouchTarget, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(fb != nil)
                    .accessibilityIdentifier("quiz-option-\(opt.key)")

                    if fb != nil, let explanation = opt.explanation, !explanation.isEmpty {
                        Text(explanation)
                            .font(.caption)
                            .foregroundStyle(ReinforceTheme.inkMuted)
                            .padding(.leading, 40)
                    }
                }
                .padding(12)
                .background(bgColor)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .stroke(borderColor, lineWidth: isSelected || isCorrectOpt || isWrongSelected ? 1.5 : 1)
                )
            }
        }
    }

    private func feedbackCard(_ fb: ImmediateFeedback) -> some View {
        let isVoided = fb.grading.voided
        let isCorrect = fb.grading.isCorrect
        let fg: Color = isVoided ? ReinforceTheme.ink : (isCorrect ? ReinforceTheme.ok : ReinforceTheme.bad)
        let bg: Color = isVoided ? ReinforceTheme.subtle : (isCorrect ? ReinforceTheme.okSoft : ReinforceTheme.badSoft)
        let explanationBlocks = ContentBlock.decodeArray(from: fb.question.explanationBlocksJson)

        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: isVoided ? "info.circle.fill" : (isCorrect ? "checkmark.circle.fill" : "xmark.circle.fill"))
                    .foregroundStyle(fg)
                Text(
                    fb.timedOut
                        ? l10n.t("study.runner.grading.timedOut")
                        : isVoided
                            ? l10n.t("study.runner.grading.voided")
                            : isCorrect
                                ? l10n.t("study.runner.grading.correct")
                                : l10n.t("study.runner.grading.incorrect")
                )
                .font(.headline)
                .foregroundStyle(fg)
            }
            .accessibilityIdentifier("quiz-feedback-banner")

            if !fb.question.answer.isEmpty {
                Text("\(l10n.t("study.runner.grading.officialAnswer")): \(fb.question.answer.joined(separator: ", "))")
                    .font(.subheadline)
                    .foregroundStyle(ReinforceTheme.ink)
            }

            if let basis = fb.question.answerBasis, !basis.isEmpty {
                Text("\(l10n.t("study.runner.grading.answerBasis")): \(basis)")
                    .font(.caption)
                    .foregroundStyle(ReinforceTheme.inkMuted)
            }

            if !explanationBlocks.isEmpty {
                Divider().background(ReinforceTheme.border)
                Text(l10n.t("study.runner.grading.explanation"))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(ReinforceTheme.inkMuted)
                ForEach(Array(explanationBlocks.enumerated()), id: \.offset) { _, block in
                    BlockRendererView(
                        block: block,
                        resolveBlobURL: { store.resolveBlobURL(for: $0) },
                        l10n: l10n
                    )
                }
            }

            if !fb.question.anchorIds.isEmpty {
                HStack(spacing: 8) {
                    ForEach(Array(fb.question.anchorIds.enumerated()), id: \.element) { idx, aid in
                        Button {
                            activeAnchor = AnchorSheetItem(id: aid)
                        } label: {
                            Label("\(l10n.t("reading.sourceAnchor")) #\(idx + 1)", systemImage: "doc.text.magnifyingglass")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(ReinforceTheme.accent)
                                .padding(.horizontal, 10)
                                .frame(minHeight: 34)
                                .background(ReinforceTheme.surface)
                                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(bg)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(fg.opacity(0.35), lineWidth: 1)
        )
    }

    // MARK: - Footer

    private var unitGraded: Bool {
        let items = viewModel.currentUnitItems
        guard !items.isEmpty else { return false }
        return items.allSatisfy { viewModel.feedback(at: $0.sessionIndex) != nil }
    }

    private var footer: some View {
        VStack(spacing: 10) {
            if !unitGraded && !viewModel.isSubmitted && !viewModel.isExpired && !viewModel.isPausedByUserOrBackground {
                confidenceSegments
            }

            HStack(spacing: 8) {
                Button {
                    viewModel.goToPreviousUnit()
                } label: {
                    Image(systemName: "chevron.left")
                        .font(.body.weight(.semibold))
                        .frame(width: 44, height: 44)
                        .foregroundStyle(viewModel.hasPrevUnit ? ReinforceTheme.ink : ReinforceTheme.inkMuted.opacity(0.4))
                }
                .buttonStyle(.plain)
                .disabled(!viewModel.hasPrevUnit)
                .accessibilityLabel(l10n.t("workspace.sidebar.prevQuestion"))

                primaryActionButton

                Button {
                    viewModel.goToNextUnit()
                } label: {
                    Image(systemName: "chevron.right")
                        .font(.body.weight(.semibold))
                        .frame(width: 44, height: 44)
                        .foregroundStyle(viewModel.hasNextUnit ? ReinforceTheme.ink : ReinforceTheme.inkMuted.opacity(0.4))
                }
                .buttonStyle(.plain)
                .disabled(!viewModel.hasNextUnit)
                .accessibilityLabel(l10n.t("workspace.sidebar.nextQuestion"))
            }
        }
        .padding(.horizontal, 14)
        .padding(.top, 10)
        .padding(.bottom, 8)
        .background(ReinforceTheme.surface)
        .overlay(alignment: .top) {
            Rectangle()
                .fill(ReinforceTheme.border)
                .frame(height: 1)
        }
    }

    @ViewBuilder
    private var primaryActionButton: some View {
        if unitGraded {
            if viewModel.hasNextUnit {
                Button {
                    viewModel.goToNextUnit()
                } label: {
                    primaryLabel(l10n.t("study.runner.nextQuestion"))
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("quiz-next-button")
            } else {
                Button {
                    viewModel.finishAndCommit()
                } label: {
                    primaryLabel(l10n.t("study.runner.finish"))
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("quiz-next-button")
            }
        } else {
            let multi = viewModel.currentUnitItems.count > 1
            Button {
                focusedIndex = nil
                viewModel.submitActiveUnit()
            } label: {
                primaryLabel(
                    multi
                        ? l10n.t("workspace.sidebar.submitGroup")
                        : l10n.t("study.runner.submitAnswer"),
                    enabled: viewModel.canSubmitActiveUnit
                )
            }
            .buttonStyle(.plain)
            .disabled(!viewModel.canSubmitActiveUnit)
            .accessibilityIdentifier("quiz-submit-button")
        }
    }

    private func primaryLabel(_ title: String, enabled: Bool = true) -> some View {
        Text(title)
            .font(.headline)
            .foregroundStyle(.white)
            .frame(maxWidth: .infinity)
            .frame(minHeight: 46)
            .background(enabled ? ReinforceTheme.accent : ReinforceTheme.accent.opacity(0.4))
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
    }

    private var confidenceSegments: some View {
        HStack(spacing: 4) {
            ForEach(Confidence5.allCases) { level in
                let active = viewModel.confidence5 == level
                Button {
                    viewModel.confidence5 = level
                } label: {
                    Text(l10n.t("workspace.confidence5.\(level.rawValue)"))
                        .font(.caption2.weight(.semibold))
                        .lineLimit(1)
                        .minimumScaleFactor(0.7)
                        .foregroundStyle(active ? ReinforceTheme.accent : ReinforceTheme.inkMuted)
                        .frame(maxWidth: .infinity)
                        .frame(minHeight: 36)
                        .background(active ? ReinforceTheme.accentSoft : ReinforceTheme.canvas)
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .stroke(active ? ReinforceTheme.accent : ReinforceTheme.border, lineWidth: 1)
                        )
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("quiz-confidence-\(level.rawValue)")
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(l10n.t("study.runner.confidence"))
    }

    // MARK: - Gates

    private var pausedCard: some View {
        VStack(spacing: 14) {
            Image(systemName: "pause.circle.fill")
                .font(.system(size: 44))
                .foregroundStyle(viewModel.pausedByBackground ? ReinforceTheme.warn : ReinforceTheme.accent)
            Text(l10n.t("study.runner.pausedTitle"))
                .font(.title3.weight(.bold))
                .foregroundStyle(ReinforceTheme.ink)
            Text(
                viewModel.pausedByBackground
                    ? l10n.t("study.runner.pausedBackground")
                    : l10n.t("study.runner.pausedManual")
            )
            .font(.subheadline)
            .foregroundStyle(ReinforceTheme.inkMuted)
            .multilineTextAlignment(.center)
            .accessibilityIdentifier(viewModel.pausedByBackground ? "quiz-paused-background-notice" : "quiz-paused-manual-notice")

            Button {
                viewModel.resumeSession()
            } label: {
                Label(l10n.t("study.runner.resume"), systemImage: "play.fill")
                    .font(.headline)
                    .foregroundStyle(.white)
                    .padding(.horizontal, 24)
                    .frame(minHeight: 48)
                    .background(ReinforceTheme.accent)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("quiz-resume-overlay-button")
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 32)
        .reinforceCard()
    }

    private var expiredCard: some View {
        VStack(spacing: 14) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 44))
                .foregroundStyle(ReinforceTheme.warn)
            Text(l10n.t("study.runner.expiredTitle"))
                .font(.title3.weight(.bold))
                .foregroundStyle(ReinforceTheme.ink)
            Text(l10n.t("study.runner.expiredDesc"))
                .font(.subheadline)
                .foregroundStyle(ReinforceTheme.inkMuted)
                .multilineTextAlignment(.center)
            Button {
                viewModel.finishAndCommit()
            } label: {
                Label(l10n.t("study.runner.finish"), systemImage: "flag.checkered")
                    .font(.headline)
                    .foregroundStyle(.white)
                    .padding(.horizontal, 24)
                    .frame(minHeight: 48)
                    .background(ReinforceTheme.accent)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            }
            .buttonStyle(.plain)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 32)
        .reinforceCard()
    }

    private var submittedReadyCard: some View {
        VStack(spacing: 14) {
            Image(systemName: "checkmark.circle.fill")
                .font(.system(size: 44))
                .foregroundStyle(ReinforceTheme.ok)
            Text(l10n.t("study.runner.summary.title"))
                .font(.title3.weight(.bold))
                .foregroundStyle(ReinforceTheme.ink)
            Button {
                viewModel.finishAndCommit()
            } label: {
                primaryLabel(l10n.t("study.runner.finish"), enabled: true)
                    .frame(maxWidth: 320)
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("quiz-submitted-finish-button")
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 32)
        .reinforceCard()
    }

    // MARK: - Small pieces

    private func notice(text: String, fg: Color, bg: Color) -> some View {
        Text(text)
            .font(.caption.weight(.medium))
            .foregroundStyle(fg)
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(bg)
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
    }

    private func badge(_ text: String, fg: Color, bg: Color) -> some View {
        Text(text)
            .font(.caption2.weight(.semibold))
            .foregroundStyle(fg)
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .background(bg)
            .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
    }

    private func questionTypeLabel(_ type: QuestionType) -> String {
        switch type {
        case .singleChoice: return l10n.t("study.runner.questionType.single_choice")
        case .multipleChoice: return l10n.t("study.runner.questionType.multiple_choice")
        case .shortAnswer: return l10n.t("study.runner.questionType.short_answer")
        case .vocab: return l10n.t("study.runner.questionType.vocab")
        case .imageQa: return l10n.t("study.runner.questionType.image_qa")
        case .imageOcclusion: return l10n.t("study.runner.questionType.image_occlusion")
        case .pinIdentify: return l10n.t("study.runner.questionType.pin_identify")
        case .pinLocate: return l10n.t("study.runner.questionType.pin_locate")
        }
    }
}
