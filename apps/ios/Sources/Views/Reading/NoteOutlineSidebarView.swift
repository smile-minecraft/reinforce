import SwiftUI

/// The right-hand pane of a note tab: every knowledge point of the note with a
/// read checkbox, the reading progress and the actions that fold read points away.
struct NoteOutlineSidebarView: View {
    let model: NoteWorkspaceModel
    let l10n: LocalizationManager
    /// Compact widths close the sheet once a point is picked.
    var onNavigate: (() -> Void)? = nil

    private static let collapseSpring = Animation.spring(response: 0.42, dampingFraction: 0.82)

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .firstTextBaseline) {
                    Text(l10n.t("workspace.sidebar.documentList"))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(ReinforceTheme.ink)
                    Spacer()
                    Text(model.progressLabel)
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(ReinforceTheme.inkMuted)
                }

                if model.checkedCount > 0 {
                    HStack(spacing: 12) {
                        Button {
                            withAnimation(Self.collapseSpring) {
                                model.showChecked.toggle()
                            }
                        } label: {
                            Text(model.showChecked ? l10n.t("workspace.sidebar.hideChecked") : l10n.t("workspace.sidebar.showChecked"))
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(ReinforceTheme.accent)
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("note-sidebar-toggle-checked")

                        Button {
                            withAnimation(Self.collapseSpring) {
                                model.resetChecked()
                            }
                        } label: {
                            Text(l10n.t("workspace.sidebar.resetChecked"))
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(ReinforceTheme.inkMuted)
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("note-sidebar-reset-checked")

                        Spacer()
                    }
                }
            }
            .padding(.horizontal, 14)
            .padding(.top, 12)
            .padding(.bottom, 6)

            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    ForEach(model.chapters) { chapter in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(chapter.heading)
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(ReinforceTheme.inkMuted)
                                .padding(.leading, CGFloat(chapter.depth) * 8 + 2)
                                .lineLimit(1)

                            ForEach(chapter.entries) { entry in
                                row(entry)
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

    private func row(_ entry: NoteCardEntry) -> some View {
        let checked = model.isChecked(entry)
        let title = model.cards[entry.cardId]?.title ?? l10n.t("workspace.tabs.card")

        return HStack(spacing: 4) {
            Button {
                model.focus(entry)
                onNavigate?()
            } label: {
                Text(title)
                    .font(.subheadline)
                    .strikethrough(checked, color: ReinforceTheme.inkMuted)
                    .foregroundStyle(checked ? ReinforceTheme.inkMuted : ReinforceTheme.ink)
                    .lineLimit(2)
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, CGFloat(entry.depth) * 6)
                    .frame(minHeight: 36)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            Button {
                withAnimation(Self.collapseSpring) {
                    model.toggleChecked(entry)
                }
            } label: {
                Image(systemName: checked ? "checkmark.circle.fill" : "circle")
                    .font(.body)
                    .foregroundStyle(checked ? ReinforceTheme.ok : ReinforceTheme.inkMuted)
                    .frame(width: 36, height: 36)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(l10n.t("workspace.sidebar.markDone", title))
            .accessibilityAddTraits(checked ? [.isSelected] : [])
        }
        .accessibilityIdentifier("note-outline-\(entry.key)")
    }
}
