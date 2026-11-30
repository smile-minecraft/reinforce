import SwiftUI

/// Nested subject folders as a selectable tree.
///
/// Selecting a folder filters the library and every session to the subjects of the
/// folder and its descendants; the play button starts a review of that folder only.
struct SubjectGroupOutlineView: View {
    let store: AppStore
    let l10n: LocalizationManager
    @Binding var selection: String?
    var onReview: ((String) -> Void)? = nil
    var compact: Bool = false
    var onManage: (() -> Void)? = nil

    @State private var collapsed: Set<String> = []

    private var nodes: [SubjectGroupNode] {
        SubjectGroupTree.build(store.subjectGroups)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 6) {
                Text(l10n.t("workspace.groups.title"))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(ReinforceTheme.inkMuted)
                Spacer()
                if let onManage {
                    Button {
                        onManage()
                    } label: {
                        Image(systemName: "folder.badge.gearshape")
                            .font(.caption)
                            .foregroundStyle(ReinforceTheme.inkMuted)
                            .frame(width: 26, height: 26)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(l10n.t("workspace.groups.manage"))
                    .accessibilityIdentifier("subject-groups-manage")
                }
            }
            .padding(.horizontal, 6)
            .padding(.bottom, 2)

            allSubjectsRow

            if nodes.isEmpty {
                Text(l10n.t("workspace.groups.empty"))
                    .font(.caption)
                    .foregroundStyle(ReinforceTheme.inkMuted)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 4)
            } else {
                rows(nodes)
            }
        }
    }

    private var allSubjectsRow: some View {
        Button {
            selection = nil
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "square.grid.2x2")
                    .font(.caption)
                    .foregroundStyle(selection == nil ? ReinforceTheme.accent : ReinforceTheme.inkMuted)
                Text(l10n.t("workspace.groups.allGroups"))
                    .font(.subheadline)
                    .foregroundStyle(selection == nil ? ReinforceTheme.accent : ReinforceTheme.ink)
                    .lineLimit(1)
                Spacer()
            }
            .padding(.horizontal, 8)
            .frame(minHeight: compact ? 32 : 36)
            .background(selection == nil ? ReinforceTheme.accentSoft : Color.clear)
            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("subject-group-all")
    }

    private func rows(_ nodes: [SubjectGroupNode]) -> some View {
        ForEach(nodes) { node in
            SubjectGroupRow(
                node: node,
                selection: $selection,
                collapsed: $collapsed,
                l10n: l10n,
                compact: compact,
                onReview: onReview
            )
        }
    }
}

private struct SubjectGroupRow: View {
    let node: SubjectGroupNode
    @Binding var selection: String?
    @Binding var collapsed: Set<String>
    let l10n: LocalizationManager
    let compact: Bool
    let onReview: ((String) -> Void)?

    private var isSelected: Bool { selection == node.id }
    private var isCollapsed: Bool { collapsed.contains(node.id) }
    private var hasChildren: Bool { !node.children.isEmpty }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 2) {
                Button {
                    if isCollapsed { collapsed.remove(node.id) } else { collapsed.insert(node.id) }
                } label: {
                    Image(systemName: isCollapsed ? "chevron.right" : "chevron.down")
                        .font(.caption2)
                        .foregroundStyle(ReinforceTheme.inkMuted)
                        .frame(width: 20, height: compact ? 32 : 36)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .opacity(hasChildren ? 1 : 0)
                .disabled(!hasChildren)
                .accessibilityLabel(l10n.t("workspace.groups.toggle", node.name))

                Button {
                    selection = node.id
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "folder")
                            .font(.caption)
                            .foregroundStyle(isSelected ? ReinforceTheme.accent : ReinforceTheme.inkMuted)
                        Text(node.name)
                            .font(.subheadline)
                            .foregroundStyle(isSelected ? ReinforceTheme.accent : ReinforceTheme.ink)
                            .lineLimit(1)
                        if !node.resolvedSubjects.isEmpty {
                            Text("\(node.resolvedSubjects.count)")
                                .font(.caption2.monospacedDigit())
                                .foregroundStyle(ReinforceTheme.inkMuted)
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.leading, CGFloat(node.depth) * 6)
                    .frame(minHeight: compact ? 32 : 36)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("subject-group-\(node.name)")

                if let onReview, !node.resolvedSubjects.isEmpty {
                    Button {
                        onReview(node.id)
                    } label: {
                        Image(systemName: "play.fill")
                            .font(.caption2)
                            .foregroundStyle(ReinforceTheme.accent)
                            .frame(width: 28, height: compact ? 32 : 36)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(l10n.t("workspace.groups.reviewNamed", node.name))
                    .accessibilityIdentifier("subject-group-review-\(node.name)")
                }
            }
            .padding(.leading, CGFloat(node.depth) * 8)
            .background(isSelected ? ReinforceTheme.accentSoft : Color.clear)
            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))

            if !isCollapsed {
                ForEach(node.children) { child in
                    SubjectGroupRow(
                        node: child,
                        selection: $selection,
                        collapsed: $collapsed,
                        l10n: l10n,
                        compact: compact,
                        onReview: onReview
                    )
                }
            }
        }
    }
}

/// Create, rename, re-parent and delete nested subject folders.
struct SubjectGroupManagerSheet: View {
    let store: AppStore
    let l10n: LocalizationManager

    @Environment(\.dismiss) private var dismiss
    @State private var editor: GroupEditorState?
    @State private var errorMessage: String?
    @State private var pendingDelete: SubjectGroup?

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if let errorMessage {
                        Text(errorMessage)
                            .font(.subheadline)
                            .foregroundStyle(ReinforceTheme.bad)
                            .padding(12)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(ReinforceTheme.badSoft)
                            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                    }

                    if let editor {
                        editorCard(editor)
                    } else {
                        introCard
                    }

                    treeCard
                }
                .padding()
            }
            .background(ReinforceTheme.canvas)
            .navigationTitle(l10n.t("workspace.groups.title"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(l10n.t("common.done")) { dismiss() }
                        .accessibilityIdentifier("subject-groups-done")
                }
                ToolbarItem(placement: .topBarLeading) {
                    Button {
                        openEditor(.create(parentId: nil))
                    } label: {
                        Label(l10n.t("workspace.groups.createRoot"), systemImage: "plus")
                    }
                    .accessibilityIdentifier("subject-groups-create-root")
                }
            }
        }
        .confirmationDialog(
            l10n.t("workspace.groups.deleteConfirm"),
            isPresented: Binding(
                get: { pendingDelete != nil },
                set: { if !$0 { pendingDelete = nil } }
            ),
            titleVisibility: .visible
        ) {
            Button(l10n.t("workspace.groups.delete"), role: .destructive) {
                if let group = pendingDelete {
                    delete(group)
                }
                pendingDelete = nil
            }
            Button(l10n.t("common.cancel"), role: .cancel) { pendingDelete = nil }
        }
    }

    private var introCard: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(l10n.t("workspace.groups.hintTitle"))
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(ReinforceTheme.ink)
            Text(l10n.t("workspace.groups.hintBody"))
                .font(.caption)
                .foregroundStyle(ReinforceTheme.inkMuted)
            Text(l10n.t("workspace.groups.selectedGroupSummary", store.activeGroupNode?.resolvedSubjects.count ?? 0, (store.activeGroupNode?.resolvedSubjects ?? []).joined(separator: ", ")))
                .font(.caption.monospacedDigit())
                .foregroundStyle(ReinforceTheme.accent)
        }
        .reinforceCard()
    }

    private var treeCard: some View {
        VStack(alignment: .leading, spacing: 6) {
            managerRows(SubjectGroupTree.build(store.subjectGroups))
            if store.subjectGroups.isEmpty {
                Text(l10n.t("workspace.groups.empty"))
                    .font(.subheadline)
                    .foregroundStyle(ReinforceTheme.inkMuted)
            }
        }
        .reinforceCard()
    }

    private func managerRows(_ nodes: [SubjectGroupNode]) -> some View {
        ForEach(nodes) { node in
            SubjectGroupManagerRow(
                node: node,
                l10n: l10n,
                onCreateChild: { _, mode in openEditor(mode) },
                onEdit: { _, mode in openEditor(mode) },
                onDelete: { group in pendingDelete = group }
            )
        }
    }

    @ViewBuilder
    private func editorCard(_ editor: GroupEditorState) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(editorTitle(editor))
                .font(.headline)
                .foregroundStyle(ReinforceTheme.ink)

            TextField(l10n.t("workspace.groups.namePlaceholder"), text: Binding(
                get: { self.editor?.name ?? "" },
                set: { self.editor?.name = $0 }
            ))
            .padding(10)
            .background(ReinforceTheme.canvas)
            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .stroke(ReinforceTheme.border, lineWidth: 1)
            )
            .accessibilityIdentifier("subject-group-name-field")

            VStack(alignment: .leading, spacing: 6) {
                Text(l10n.t("workspace.groups.parentLabel"))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(ReinforceTheme.inkMuted)
                Picker(l10n.t("workspace.groups.parentLabel"), selection: Binding(
                    get: { self.editor?.parentId ?? "" },
                    set: { self.editor?.parentId = $0.isEmpty ? nil : $0 }
                )) {
                    Text(l10n.t("workspace.groups.parentNone")).tag("")
                    ForEach(parentOptions(editor), id: \.id) { node in
                        Text(String(repeating: "　", count: node.depth) + node.name).tag(node.id)
                    }
                }
                .pickerStyle(.menu)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(8)
                .background(ReinforceTheme.canvas)
                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .stroke(ReinforceTheme.border, lineWidth: 1)
                )
            }

            VStack(alignment: .leading, spacing: 6) {
                Text(l10n.t("workspace.groups.subjectsLabel"))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(ReinforceTheme.inkMuted)
                if store.subjects.isEmpty {
                    Text(l10n.t("workspace.groups.noSubjectsAvailable"))
                        .font(.caption)
                        .foregroundStyle(ReinforceTheme.inkMuted)
                } else {
                    FlowChips(
                        values: store.subjects.map(\.subject),
                        selected: Set(editor.subjects),
                        onToggle: { subject in
                            guard var current = self.editor else { return }
                            if let idx = current.subjects.firstIndex(of: subject) {
                                current.subjects.remove(at: idx)
                            } else {
                                current.subjects.append(subject)
                            }
                            self.editor = current
                        }
                    )
                }
            }

            HStack(spacing: 10) {
                Button {
                    save(editor)
                } label: {
                    Text(l10n.t("workspace.groups.save"))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.white)
                        .padding(.horizontal, 16)
                        .frame(minHeight: 40)
                        .background(ReinforceTheme.accent)
                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("subject-group-save")

                Button {
                    self.editor = nil
                } label: {
                    Text(l10n.t("common.cancel"))
                        .font(.subheadline)
                        .foregroundStyle(ReinforceTheme.inkMuted)
                        .padding(.horizontal, 12)
                        .frame(minHeight: 40)
                }
                .buttonStyle(.plain)
            }
        }
        .reinforceCard()
    }

    private func editorTitle(_ editor: GroupEditorState) -> String {
        switch editor.mode {
        case .create(let parentId):
            return parentId == nil
                ? l10n.t("workspace.groups.createRoot")
                : l10n.t("workspace.groups.createChild")
        case .edit:
            return l10n.t("workspace.groups.edit")
        }
    }

    private func parentOptions(_ editor: GroupEditorState) -> [SubjectGroupNode] {
        switch editor.mode {
        case .create:
            return SubjectGroupTree.flatten(SubjectGroupTree.build(store.subjectGroups))
        case .edit(let group):
            return SubjectGroupTree.parentCandidates(store.subjectGroups, excluding: group.id)
        }
    }

    private func openEditor(_ mode: GroupEditorState.Mode) {
        errorMessage = nil
        switch mode {
        case .create(let parentId):
            editor = GroupEditorState(mode: .create(parentId: parentId), name: "", parentId: parentId, subjects: [])
        case .edit(let group):
            editor = GroupEditorState(
                mode: .edit(group),
                name: group.name,
                parentId: group.parentId,
                subjects: group.subjects
            )
        }
    }

    private func save(_ state: GroupEditorState) {
        errorMessage = nil
        let trimmed = state.name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            errorMessage = l10n.t("workspace.groups.namePlaceholder")
            return
        }
        do {
            switch state.mode {
            case .create:
                let created = try store.createSubjectGroup(
                    parentId: state.parentId,
                    name: trimmed,
                    subjects: state.subjects
                )
                store.selectedGroupId = created.id
            case .edit(let group):
                try store.updateSubjectGroup(
                    id: group.id,
                    parentId: state.parentId,
                    name: trimmed,
                    subjects: state.subjects
                )
            }
            editor = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func delete(_ group: SubjectGroup) {
        errorMessage = nil
        do {
            try store.deleteSubjectGroup(id: group.id)
            if case .edit(let editing) = editor?.mode, editing.id == group.id {
                editor = nil
            }
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

private struct SubjectGroupManagerRow: View {
    let node: SubjectGroupNode
    let l10n: LocalizationManager
    /// The row passes the node it was built for so child rows bind their own actions.
    let onCreateChild: (SubjectGroupNode, GroupEditorState.Mode) -> Void
    let onEdit: (SubjectGroup, GroupEditorState.Mode) -> Void
    let onDelete: (SubjectGroup) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                Image(systemName: "folder")
                    .font(.caption)
                    .foregroundStyle(ReinforceTheme.inkMuted)
                VStack(alignment: .leading, spacing: 2) {
                    Text(node.name)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(ReinforceTheme.ink)
                    if !node.resolvedSubjects.isEmpty {
                        Text(node.resolvedSubjects.joined(separator: ", "))
                            .font(.caption2)
                            .foregroundStyle(ReinforceTheme.inkMuted)
                            .lineLimit(1)
                    }
                }
                Spacer()
                Button {
                    onCreateChild(node, .create(parentId: node.id))
                } label: {
                    Image(systemName: "folder.badge.plus")
                        .font(.caption)
                        .foregroundStyle(ReinforceTheme.accent)
                        .frame(width: 30, height: 30)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(l10n.t("workspace.groups.createChild"))

                Button {
                    onEdit(node.group, .edit(node.group))
                } label: {
                    Image(systemName: "pencil")
                        .font(.caption)
                        .foregroundStyle(ReinforceTheme.ink)
                        .frame(width: 30, height: 30)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(l10n.t("workspace.groups.edit"))

                Button {
                    onDelete(node.group)
                } label: {
                    Image(systemName: "trash")
                        .font(.caption)
                        .foregroundStyle(ReinforceTheme.bad)
                        .frame(width: 30, height: 30)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(l10n.t("workspace.groups.delete"))
            }
            .padding(.leading, CGFloat(node.depth) * 14)

            ForEach(node.children) { child in
                SubjectGroupManagerRow(
                    node: child,
                    l10n: l10n,
                    onCreateChild: { child, mode in onCreateChild(child, mode) },
                    onEdit: { group, mode in onEdit(group, mode) },
                    onDelete: { group in onDelete(group) }
                )
            }
        }
    }
}

struct GroupEditorState: Identifiable {
    enum Mode {
        case create(parentId: String?)
        case edit(SubjectGroup)
    }

    let id = UUID()
    var mode: Mode
    var name: String
    var parentId: String?
    var subjects: [String]
}

/// Wrapping chip row used by the group editor.
struct FlowChips: View {
    let values: [String]
    let selected: Set<String>
    let onToggle: (String) -> Void

    private let columns = [GridItem(.adaptive(minimum: 96), spacing: 8)]

    var body: some View {
        LazyVGrid(columns: columns, alignment: .leading, spacing: 8) {
            ForEach(values, id: \.self) { value in
                let active = selected.contains(value)
                Button {
                    onToggle(value)
                } label: {
                    Text(value)
                        .font(.caption.weight(.medium))
                        .lineLimit(1)
                        .foregroundStyle(active ? ReinforceTheme.accent : ReinforceTheme.inkMuted)
                        .padding(.horizontal, 10)
                        .frame(maxWidth: .infinity, minHeight: 34)
                        .background(active ? ReinforceTheme.accentSoft : ReinforceTheme.canvas)
                        .clipShape(Capsule())
                        .overlay(
                            Capsule().stroke(active ? ReinforceTheme.accent : ReinforceTheme.border, lineWidth: 1)
                        )
                }
                .buttonStyle(.plain)
            }
        }
    }
}
