import SwiftUI
import UniformTypeIdentifiers

/// App host: owns the workspace, the sheets that sit above it, and the deep-link
/// and session handoffs that change which tab is in front.
struct RootNavigationView: View {
    let store: AppStore
    let l10n: LocalizationManager

    @Environment(\.scenePhase) private var scenePhase
    @State private var workspace: WorkspaceStore
    @State private var showFileImporter = false
    @State private var showSyncSheet = false
    @State private var showGroupManager = false
    @State private var activeExportContext: PDFExportContext? = nil

    init(store: AppStore, l10n: LocalizationManager) {
        self.store = store
        self.l10n = l10n
        self._workspace = State(initialValue: WorkspaceStore(store: store, l10n: l10n))
    }

    private static var allowedImportTypes: [UTType] {
        var types: [UTType] = [.folder, .json, .plainText]
        if let jsonl = UTType(filenameExtension: "jsonl") {
            types.insert(jsonl, at: 1)
        }
        return types
    }

    var body: some View {
        WorkspaceShellView(
            store: store,
            l10n: l10n,
            workspace: workspace,
            onRequestImport: triggerImport,
            onOpenSync: { showSyncSheet = true },
            onRequestExport: { activeExportContext = $0 },
            onOpenGroupManager: { showGroupManager = true }
        )
        .fileImporter(
            isPresented: $showFileImporter,
            allowedContentTypes: Self.allowedImportTypes,
            allowsMultipleSelection: false
        ) { result in
            switch result {
            case .success(let urls):
                if let url = urls.first {
                    store.importBundle(from: url, l10n: l10n)
                }
            case .failure(let error):
                store.importErrorMessage = error.localizedDescription
            }
        }
        .sheet(isPresented: $showSyncSheet) {
            ServerSyncSheet(store: store, l10n: l10n)
        }
        .sheet(isPresented: $showGroupManager) {
            SubjectGroupManagerSheet(store: store, l10n: l10n)
        }
        .sheet(item: $activeExportContext) { context in
            PDFExportSheet(
                context: context,
                store: store,
                l10n: l10n,
                onRequestServerSetup: {
                    activeExportContext = nil
                    showSyncSheet = true
                }
            )
        }
        .onChange(of: scenePhase) { _, phase in
            // Every open session tab answers the app-wide phase change, not only the
            // one in front, so backgrounding never times a hidden question out.
            for tab in workspace.tabs {
                tab.quiz?.handleScenePhaseChange(phase)
            }
        }
        .onChange(of: store.pendingSessionLaunch?.id) { _, _ in
            applyPendingSessionLaunch()
        }
        .onChange(of: store.pendingDeepLink) { _, _ in
            applyPendingDeepLinkIfAny()
        }
        .onAppear {
            applyPendingSessionLaunch()
            applyPendingDeepLinkIfAny()
        }
    }

    private func applyPendingSessionLaunch() {
        guard let launch = store.consumeSessionLaunch() else { return }
        showSyncSheet = false
        activeExportContext = nil
        workspace.openSession(launch)
    }

    private func applyPendingDeepLinkIfAny() {
        guard let target = store.consumePendingDeepLink() else { return }

        showSyncSheet = false
        showGroupManager = false
        activeExportContext = nil
        workspace.mobileRightOpen = false
        workspace.mobileLeftOpen = false

        switch target {
        case .card(let id):
            workspace.openCard(id: id)
        case .question(let id):
            workspace.openQuestion(id: id)
        case .note(let id):
            if let note = store.notes.first(where: { $0.id == id }) ?? (try? store.database.note(id: id)) {
                workspace.openNote(note)
            } else {
                workspace.openHome()
            }
        }
    }

    private func triggerImport() {
        if let path = store.uiTestImportPath, !path.isEmpty {
            store.importBundleAtPath(path, l10n: l10n)
        } else {
            showFileImporter = true
        }
    }
}
