import SwiftUI

/// The right-hand question list of a session tab: every unit grouped by subject
/// and exam set so any question is reachable without walking the whole set.
struct QuizQuestionSidebarView: View {
    let viewModel: QuizSessionViewModel
    let l10n: LocalizationManager
    /// Compact widths close the sheet once a question is picked.
    var onNavigate: (() -> Void)? = nil

    @State private var collapsedSubjects: Set<String> = []

    private var buckets: [QuestionUnitSubjectBucket] {
        QuestionUnits.grouped(viewModel.units, ungroupedExamLabel: l10n.t("workspace.sidebar.ungroupedExam"))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline) {
                Text(l10n.t("workspace.sidebar.questionList"))
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(ReinforceTheme.ink)
                Spacer()
                Text(l10n.t("workspace.sidebar.answeredCount", viewModel.answeredCount, viewModel.totalQuestionCount))
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(ReinforceTheme.inkMuted)
            }
            .padding(.horizontal, 14)
            .padding(.top, 12)
            .padding(.bottom, 6)

            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    ForEach(buckets) { bucket in
                        VStack(alignment: .leading, spacing: 4) {
                            Button {
                                if collapsedSubjects.contains(bucket.subject) {
                                    collapsedSubjects.remove(bucket.subject)
                                } else {
                                    collapsedSubjects.insert(bucket.subject)
                                }
                            } label: {
                                HStack(spacing: 4) {
                                    Text(bucket.subject)
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(ReinforceTheme.ink)
                                    Spacer()
                                    Image(systemName: collapsedSubjects.contains(bucket.subject) ? "chevron.right" : "chevron.down")
                                        .font(.caption2)
                                        .foregroundStyle(ReinforceTheme.inkMuted)
                                }
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)

                            if !collapsedSubjects.contains(bucket.subject) {
                                ForEach(bucket.exams) { exam in
                                    if exam.label != bucket.subject {
                                        Text(exam.label)
                                            .font(.caption2)
                                            .foregroundStyle(ReinforceTheme.inkMuted)
                                            .padding(.leading, 2)
                                    }
                                    ForEach(exam.units) { unit in
                                        unitRow(unit)
                                    }
                                }
                            }
                        }
                    }
                }
                .padding(.horizontal, 10)
                .padding(.bottom, 16)
            }
        }
        .background(ReinforceTheme.canvas)
    }

    private func unitRow(_ unit: QuestionUnit) -> some View {
        let unitIndex = viewModel.units.firstIndex { $0.id == unit.id } ?? 0
        let state = viewModel.unitState(unit)
        let isActive = viewModel.activeUnitIndex == unitIndex
        let numbers = unit.questionNumbers
        let label: String = {
            if numbers.count > 1, let first = numbers.first, let last = numbers.last {
                return l10n.t("workspace.sidebar.questionRange", first, last)
            }
            return l10n.t("workspace.sidebar.questionNumber", numbers.first ?? 1)
        }()

        return Button {
            viewModel.selectUnit(unitIndex)
            onNavigate?()
        } label: {
            HStack(spacing: 8) {
                Image(systemName: state.iconName)
                    .font(.caption)
                    .foregroundStyle(stateColor(state))
                Text(label)
                    .font(.subheadline)
                    .foregroundStyle(isActive ? ReinforceTheme.accent : ReinforceTheme.ink)
                    .lineLimit(1)
                Spacer(minLength: 2)
                if unit.items.count > 1 {
                    Text("\(unit.items.count)")
                        .font(.caption2.monospacedDigit().weight(.semibold))
                        .foregroundStyle(ReinforceTheme.inkMuted)
                        .padding(.horizontal, 5)
                        .padding(.vertical, 1)
                        .background(ReinforceTheme.subtle)
                        .clipShape(Capsule())
                }
            }
            .padding(.horizontal, 8)
            .frame(minHeight: 36)
            .background(isActive ? ReinforceTheme.accentSoft : Color.clear)
            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("quiz-unit-row-\(label)")
    }

    private func stateColor(_ state: QuestionUnitState) -> Color {
        switch state {
        case .open: return ReinforceTheme.inkMuted
        case .answered: return ReinforceTheme.accent
        case .correct: return ReinforceTheme.ok
        case .wrong: return ReinforceTheme.bad
        }
    }
}
