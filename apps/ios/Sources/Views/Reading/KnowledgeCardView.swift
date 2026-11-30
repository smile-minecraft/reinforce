import SwiftUI

struct KnowledgeCardView: View {
    let card: KnowledgeCard
    let store: AppStore
    let l10n: LocalizationManager
    var showCardLink: Bool = false
    var onOpenCard: ((String) -> Void)?
    var onOpenAnchor: ((String) -> Void)?
    /// Read state of this knowledge point inside the note checklist, when shown.
    var checked: Bool? = nil
    var onToggleChecked: (() -> Void)? = nil
    /// Questions linked through `tests` edges; shown next to the practice action.
    var relatedQuestionCount: Int = 0
    var onPractice: (() -> Void)? = nil

    private var blocks: [ContentBlock] {
        ContentBlock.decodeArray(from: card.blocksJson)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .top, spacing: 10) {
                if let checked, let onToggleChecked {
                    Button {
                        onToggleChecked()
                    } label: {
                        Image(systemName: checked ? "checkmark.circle.fill" : "circle")
                            .font(.title3)
                            .foregroundStyle(checked ? ReinforceTheme.ok : ReinforceTheme.inkMuted)
                            .frame(width: 32, height: 32)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(l10n.t("workspace.sidebar.markDone", card.title))
                    .accessibilityAddTraits(checked ? [.isSelected] : [])
                }

                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        Text(card.title)
                            .font(.headline)
                            .foregroundStyle(ReinforceTheme.ink)
                            .strikethrough(checked == true, color: ReinforceTheme.inkMuted)
                        verificationBadge
                    }

                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            Text(card.subject)
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(ReinforceTheme.inkMuted)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background(ReinforceTheme.subtle)
                                .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))

                            ForEach(card.topics, id: \.self) { topic in
                                Text(topic)
                                    .font(.caption2)
                                    .foregroundStyle(ReinforceTheme.inkMuted)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 3)
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 6, style: .continuous)
                                            .stroke(ReinforceTheme.border, lineWidth: 1)
                                    )
                            }
                        }
                    }
                }

                Spacer(minLength: 4)

                if showCardLink, let onOpenCard {
                    Button {
                        onOpenCard(card.id)
                    } label: {
                        Label(l10n.t("reading.openCard"), systemImage: "arrow.up.right")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(ReinforceTheme.accent)
                            .padding(.horizontal, 10)
                            .frame(minHeight: 34)
                            .background(ReinforceTheme.accentSoft)
                            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                    }
                    .buttonStyle(.plain)
                }
            }

            VStack(alignment: .leading, spacing: 12) {
                ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                    BlockRendererView(
                        block: block,
                        resolveBlobURL: { store.resolveBlobURL(for: $0) },
                        l10n: l10n,
                        onOpenCard: onOpenCard
                    )
                }
            }

            if let onPractice {
                Divider().background(ReinforceTheme.border)
                HStack(spacing: 8) {
                    Button {
                        onPractice()
                    } label: {
                        HStack(spacing: 6) {
                            Image(systemName: "play.fill").font(.caption2)
                            Text(l10n.t("workspace.sidebar.relatedQuestions"))
                                .font(.caption.weight(.semibold))
                            if relatedQuestionCount > 0 {
                                Text("\(relatedQuestionCount)")
                                    .font(.caption2.monospacedDigit().weight(.semibold))
                                    .padding(.horizontal, 5)
                                    .padding(.vertical, 1)
                                    .background(ReinforceTheme.surface.opacity(0.6))
                                    .clipShape(Capsule())
                            }
                        }
                        .foregroundStyle(ReinforceTheme.accent)
                        .padding(.horizontal, 10)
                        .frame(minHeight: 34)
                        .background(ReinforceTheme.accentSoft)
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("card-practice-\(card.id)")

                    Spacer()
                }
            }

            if !card.anchorIds.isEmpty, let onOpenAnchor {
                Divider().background(ReinforceTheme.border)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        Text(l10n.t("reading.sources"))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(ReinforceTheme.inkMuted)

                        ForEach(Array(card.anchorIds.enumerated()), id: \.element) { idx, anchorId in
                            Button {
                                onOpenAnchor(anchorId)
                            } label: {
                                Label(
                                    "\(l10n.t("reading.sourceAnchor")) #\(idx + 1)",
                                    systemImage: "doc.text.magnifyingglass"
                                )
                                .font(.caption.weight(.medium))
                                .foregroundStyle(ReinforceTheme.accent)
                                .padding(.horizontal, 10)
                                .frame(minHeight: 34)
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
            }
        }
        .opacity(checked == true ? 0.72 : 1)
        .reinforceCard()
    }

    private var verificationBadge: some View {
        let verified = card.verification == .verified
        return Label(
            verified ? l10n.t("common.verified") : l10n.t("common.unchecked"),
            systemImage: verified ? "checkmark.circle.fill" : "clock"
        )
        .font(.caption2.weight(.medium))
        .foregroundStyle(verified ? ReinforceTheme.ok : ReinforceTheme.warn)
        .padding(.horizontal, 7)
        .padding(.vertical, 3)
        .background(verified ? ReinforceTheme.okSoft : ReinforceTheme.warnSoft)
        .clipShape(Capsule())
    }
}
