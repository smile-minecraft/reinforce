import SwiftUI

/// The reading column of a note tab: one straight list of chapters and knowledge
/// points, with read points folded away so the remaining queue moves up smoothly.
struct NoteReadingView: View {
    let model: NoteWorkspaceModel
    let store: AppStore
    let l10n: LocalizationManager
    var onOpenCard: (String) -> Void
    var onRequestExport: ((PDFExportContext) -> Void)? = nil

    @State private var activeAnchor: AnchorSheetItem?

    private static let collapseSpring = Animation.spring(response: 0.42, dampingFraction: 0.82)

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    header

                    if let error = model.errorMessage {
                        notice(error, fg: ReinforceTheme.bad, bg: ReinforceTheme.badSoft)
                    }

                    if let practice = model.practiceError {
                        notice(practice, fg: ReinforceTheme.warn, bg: ReinforceTheme.warnSoft)
                    }

                    if model.allChecked {
                        allCheckedCard
                    }

                    ForEach(model.chapters) { chapter in
                        chapterSection(chapter)
                    }
                }
                .padding()
                .frame(maxWidth: 840, alignment: .leading)
                .frame(maxWidth: .infinity)
                .animation(Self.collapseSpring, value: model.checkedKeys)
                .animation(Self.collapseSpring, value: model.showChecked)
            }
            .background(ReinforceTheme.canvas)
            .onChange(of: model.focusTarget) { _, target in
                guard let target else { return }
                withAnimation(.easeInOut(duration: 0.25)) {
                    proxy.scrollTo(target, anchor: .top)
                }
                model.clearFocus()
            }
        }
        .sheet(item: $activeAnchor) { item in
            AnchorViewerSheet(anchorId: item.id, store: store, l10n: l10n)
        }
        .onAppear { model.loadIfNeeded() }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text(model.note.subject)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(ReinforceTheme.accent)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 4)
                    .background(ReinforceTheme.accentSoft)
                    .clipShape(Capsule())

                Spacer(minLength: 4)

                if let onRequestExport {
                    Button {
                        onRequestExport(.note(id: model.note.id, title: model.note.title))
                    } label: {
                        Label(l10n.t("export.shortButton"), systemImage: "square.and.arrow.up")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(ReinforceTheme.accent)
                            .padding(.horizontal, 10)
                            .frame(minHeight: 32)
                            .background(ReinforceTheme.accentSoft)
                            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("note-export-pdf-button")
                }
            }

            Text(model.note.title)
                .font(.largeTitle.weight(.bold))
                .foregroundStyle(ReinforceTheme.ink)

            HStack(spacing: 8) {
                Text(model.progressLabel)
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(ReinforceTheme.inkMuted)
                    .accessibilityIdentifier("note-checked-progress")

                if model.checkedCount > 0 {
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
                }

                Spacer()
            }
        }
    }

    private var allCheckedCard: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(l10n.t("workspace.sidebar.allCheckedTitle"))
                .font(.headline)
                .foregroundStyle(ReinforceTheme.ink)
            Text(l10n.t("workspace.sidebar.allCheckedDesc"))
                .font(.subheadline)
                .foregroundStyle(ReinforceTheme.inkMuted)
            HStack(spacing: 10) {
                Button {
                    withAnimation(Self.collapseSpring) {
                        model.resetChecked()
                    }
                } label: {
                    Text(l10n.t("workspace.sidebar.resetChecked"))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.white)
                        .padding(.horizontal, 14)
                        .frame(minHeight: 40)
                        .background(ReinforceTheme.accent)
                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                .buttonStyle(.plain)

                Button {
                    withAnimation(Self.collapseSpring) {
                        model.showChecked = true
                    }
                } label: {
                    Text(l10n.t("workspace.sidebar.showChecked"))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(ReinforceTheme.accent)
                        .padding(.horizontal, 14)
                        .frame(minHeight: 40)
                        .background(ReinforceTheme.accentSoft)
                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                .buttonStyle(.plain)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(ReinforceTheme.accentSoft)
        .clipShape(RoundedRectangle(cornerRadius: ReinforceTheme.cardCornerRadius, style: .continuous))
    }

    @ViewBuilder
    private func chapterSection(_ chapter: NoteChapter) -> some View {
        let visible = model.visibleEntries(in: chapter)
        let hidden = model.isChapterHidden(chapter)

        if !hidden {
            VStack(alignment: .leading, spacing: 14) {
                VStack(alignment: .leading, spacing: 6) {
                    Text(chapter.heading)
                        .font(chapter.depth == 0 ? .title2.weight(.bold) : .title3.weight(.semibold))
                        .foregroundStyle(ReinforceTheme.ink)
                    if let intro = chapter.introMarkdown, !intro.isEmpty {
                        MarkdownBlockView(text: intro, muted: true)
                    }
                }
                .padding(.top, chapter.depth == 0 ? 12 : 4)
                .overlay(alignment: .bottom) {
                    Divider().background(ReinforceTheme.border)
                }

                VStack(alignment: .leading, spacing: 14) {
                    ForEach(chapter.entries) { entry in
                        if !model.isHidden(entry) {
                            entryView(entry)
                                .id(entry.key)
                                .transition(
                                    .asymmetric(
                                        insertion: .opacity.combined(with: .move(edge: .top)),
                                        removal: .opacity.combined(with: .scale(scale: 0.94, anchor: .top))
                                    )
                                )
                        }
                    }
                }
                .padding(.leading, chapter.depth > 0 ? 12 : 0)

                if visible.isEmpty && !model.showChecked {
                    Text(l10n.t("workspace.sidebar.chapterDone"))
                        .font(.caption)
                        .foregroundStyle(ReinforceTheme.inkMuted)
                }
            }
            .transition(.opacity)
        }
    }

    @ViewBuilder
    private func entryView(_ entry: NoteCardEntry) -> some View {
        if let card = model.cards[entry.cardId] {
            KnowledgeCardView(
                card: card,
                store: store,
                l10n: l10n,
                showCardLink: true,
                onOpenCard: onOpenCard,
                onOpenAnchor: { activeAnchor = AnchorSheetItem(id: $0) },
                checked: model.isChecked(entry),
                onToggleChecked: {
                    withAnimation(Self.collapseSpring) {
                        model.toggleChecked(entry)
                    }
                },
                relatedQuestionCount: model.relatedQuestionCount(for: card.id),
                onPractice: { model.practice(card: card) }
            )
        } else {
            Text(l10n.t("reading.missingCard"))
                .font(.subheadline)
                .foregroundStyle(ReinforceTheme.bad)
                .reinforceCard()
        }
    }

    private func notice(_ text: String, fg: Color, bg: Color) -> some View {
        Text(text)
            .font(.subheadline)
            .foregroundStyle(fg)
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(bg)
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
    }
}
