import SwiftUI

/// Left column: primary pages, sync, nested subject folders and the note library.
struct WorkspaceSidebarView: View {
    let store: AppStore
    let l10n: LocalizationManager
    let workspace: WorkspaceStore
    var onRequestImport: () -> Void
    var onOpenSync: () -> Void
    var onOpenGroupManager: () -> Void
    var onNavigate: (() -> Void)?

    @State private var showNotes: Bool = true
    @State private var launchError: String?

    private var activeKind: WorkspaceTabKind? {
        workspace.activeTab?.kind
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                primaryNav
                syncRow
                SubjectGroupOutlineView(
                    store: store,
                    l10n: l10n,
                    selection: Binding(
                        get: { store.selectedGroupId },
                        set: { store.selectedGroupId = $0 }
                    ),
                    onReview: { groupId in
                        startGroupReview(groupId)
                    },
                    compact: false,
                    onManage: {
                        onNavigate?()
                        onOpenGroupManager()
                    }
                )
                .accessibilityIdentifier("sidebar-subject-groups")
                notesSection
                if let launchError {
                    Text(launchError)
                        .font(.caption)
                        .foregroundStyle(ReinforceTheme.warn)
                        .padding(8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(ReinforceTheme.warnSoft)
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                }
                footer
            }
            .padding(.horizontal, 8)
            .padding(.top, 12)
            .padding(.bottom, 20)
        }
        .background(ReinforceTheme.canvas)
        .accessibilityIdentifier("ipad-sidebar")
    }

    private var primaryNav: some View {
        VStack(spacing: 2) {
            navRow(
                title: l10n.t("nav.reading"),
                icon: "book.closed",
                active: activeKind == .home || activeKind == .note || activeKind == .card,
                identifier: "sidebar-reading"
            ) {
                workspace.openHome()
                onNavigate?()
            }
            navRow(
                title: l10n.t("nav.study"),
                icon: "checklist",
                active: activeKind == .study,
                identifier: "sidebar-study"
            ) {
                workspace.openStudy()
                onNavigate?()
            }
            navRow(
                title: l10n.t("nav.practical"),
                icon: "timer",
                active: activeKind == .practical,
                identifier: "sidebar-practical"
            ) {
                workspace.openPractical()
                onNavigate?()
            }
        }
    }

    private func navRow(
        title: String,
        icon: String,
        active: Bool,
        identifier: String,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: icon)
                    .font(.subheadline)
                    .frame(width: 20)
                Text(title)
                    .font(.subheadline)
                    .lineLimit(1)
                Spacer(minLength: 0)
            }
            .foregroundStyle(active ? ReinforceTheme.accent : ReinforceTheme.inkMuted)
            .padding(.horizontal, 8)
            .frame(minHeight: 38)
            .background(active ? ReinforceTheme.accentSoft : Color.clear)
            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(identifier)
    }

    private var syncRow: some View {
        Button {
            onNavigate?()
            onOpenSync()
        } label: {
            HStack(spacing: 8) {
                Image(systemName: syncIconName)
                    .font(.subheadline)
                    .foregroundStyle(syncTintColor)
                    .frame(width: 20)
                Text(syncLabel)
                    .font(.subheadline)
                    .foregroundStyle(syncTintColor)
                    .lineLimit(1)
                Spacer(minLength: 0)
                if store.syncManager.totalPendingCount > 0 {
                    Text("\(store.syncManager.totalPendingCount)")
                        .font(.caption2.monospacedDigit().weight(.semibold))
                        .foregroundStyle(ReinforceTheme.warn)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(ReinforceTheme.warnSoft)
                        .clipShape(Capsule())
                }
            }
            .padding(.horizontal, 8)
            .frame(minHeight: 36)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("sidebar-sync-button")
    }

    private var notesSection: some View {
        VStack(alignment: .leading, spacing: 2) {
            Button {
                showNotes.toggle()
            } label: {
                HStack(spacing: 6) {
                    Text(l10n.t("reading.notesHeading"))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(ReinforceTheme.inkMuted)
                    Text("\(store.filteredNotes.count)")
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(ReinforceTheme.inkMuted)
                    Spacer()
                    Image(systemName: showNotes ? "chevron.down" : "chevron.right")
                        .font(.caption2)
                        .foregroundStyle(ReinforceTheme.inkMuted)
                }
                .padding(.horizontal, 6)
                .frame(minHeight: 28)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if showNotes {
                if store.filteredNotes.isEmpty {
                    Text(l10n.t("reading.noNotes"))
                        .font(.caption)
                        .foregroundStyle(ReinforceTheme.inkMuted)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 4)
                } else {
                    ForEach(store.filteredNotes, id: \.id) { note in
                        Button {
                            workspace.openNote(note)
                            onNavigate?()
                        } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "doc.text")
                                    .font(.caption)
                                    .foregroundStyle(ReinforceTheme.inkMuted)
                                Text(note.title)
                                    .font(.subheadline)
                                    .foregroundStyle(ReinforceTheme.ink)
                                    .lineLimit(1)
                                Spacer(minLength: 0)
                            }
                            .padding(.horizontal, 8)
                            .frame(minHeight: 32)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("note-row-\(note.title)")
                    }
                }
            }
        }
    }

    private var footer: some View {
        VStack(alignment: .leading, spacing: 2) {
            Divider().background(ReinforceTheme.border).padding(.vertical, 4)

            Button {
                onNavigate?()
                onRequestImport()
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "square.and.arrow.down")
                        .font(.subheadline)
                    Text(l10n.t("import.button"))
                        .font(.subheadline)
                    Spacer(minLength: 0)
                }
                .foregroundStyle(ReinforceTheme.inkMuted)
                .padding(.horizontal, 8)
                .frame(minHeight: 36)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("sidebar-import-button")

            languageMenu
        }
    }

    private var languageMenu: some View {
        Menu {
            ForEach(AppLanguage.allCases) { option in
                Button {
                    l10n.language = option
                } label: {
                    HStack {
                        Text(languageLabel(option))
                        if l10n.language == option {
                            Image(systemName: "checkmark")
                        }
                    }
                }
            }
        } label: {
            HStack(spacing: 8) {
                Image(systemName: "globe")
                    .font(.subheadline)
                Text(languageLabel(l10n.language))
                    .font(.subheadline)
                Spacer(minLength: 0)
            }
            .foregroundStyle(ReinforceTheme.inkMuted)
            .padding(.horizontal, 8)
            .frame(minHeight: 36)
            .contentShape(Rectangle())
        }
        .accessibilityIdentifier("toolbar-language-menu")
    }

    private func languageLabel(_ lang: AppLanguage) -> String {
        switch lang {
        case .system: return l10n.t("app.language.system")
        case .en: return l10n.t("app.language.en")
        case .zhTW: return l10n.t("app.language.zhTW")
        }
    }

    private func startGroupReview(_ groupId: String) {
        launchError = nil
        do {
            let launched = try store.startSubjectGroupExam(groupId: groupId)
            if !launched {
                launchError = l10n.t("study.options.emptySessionError")
            } else {
                onNavigate?()
            }
        } catch {
            launchError = error.localizedDescription
        }
    }

    private var syncIconName: String {
        switch store.syncManager.status {
        case .signedOut: return "icloud"
        case .syncing: return "arrow.triangle.2.circlepath.icloud"
        case .idle: return "checkmark.icloud"
        case .offlineQueued: return "wifi.slash"
        case .error, .authExpired: return "exclamationmark.icloud"
        }
    }

    private var syncTintColor: Color {
        switch store.syncManager.status {
        case .signedOut: return ReinforceTheme.inkMuted
        case .syncing: return ReinforceTheme.accent
        case .idle: return ReinforceTheme.ok
        case .offlineQueued: return ReinforceTheme.warn
        case .error, .authExpired: return ReinforceTheme.bad
        }
    }

    private var syncLabel: String {
        switch store.syncManager.status {
        case .signedOut: return l10n.t("sync.status.signedOut")
        case .syncing: return l10n.t("sync.status.syncing")
        case .idle: return l10n.t("sync.status.synced")
        case .offlineQueued(let count): return l10n.t("sync.status.offlineQueued", count)
        case .error: return l10n.t("sync.status.error")
        case .authExpired: return l10n.t("sync.status.authExpired")
        }
    }
}
