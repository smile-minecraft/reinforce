import Foundation

/// One nested subject folder with the subjects of its whole subtree.
struct SubjectGroupNode: Identifiable {
    let group: SubjectGroup
    let depth: Int
    let children: [SubjectGroupNode]
    /// Subjects of this folder plus every descendant folder, deduplicated and sorted.
    let resolvedSubjects: [String]

    var id: String { group.id }
    var name: String { group.name }
}

/// Builds and walks the nested subject folder tree.
///
/// Groups are ordered by `sortOrder`, then name, then id so the sidebar is stable
/// across restarts. A folder whose parent is missing is promoted to the top level
/// instead of disappearing, and a cycle in the parent chain is broken by skipping
/// the repeated child.
enum SubjectGroupTree {
    static func build(_ groups: [SubjectGroup]) -> [SubjectGroupNode] {
        let sorted = groups.sorted { lhs, rhs in
            if lhs.sortOrder != rhs.sortOrder { return lhs.sortOrder < rhs.sortOrder }
            if lhs.name != rhs.name { return lhs.name < rhs.name }
            return lhs.id < rhs.id
        }

        let knownIds = Set(sorted.map(\.id))
        var childrenByParent: [String: [SubjectGroup]] = [:]
        var roots: [SubjectGroup] = []
        for group in sorted {
            if let parentId = group.parentId, knownIds.contains(parentId) {
                childrenByParent[parentId, default: []].append(group)
            } else {
                roots.append(group)
            }
        }

        func resolve(_ group: SubjectGroup, depth: Int, trail: Set<String>) -> SubjectGroupNode {
            var nextTrail = trail
            nextTrail.insert(group.id)
            let children = (childrenByParent[group.id] ?? [])
                .filter { !nextTrail.contains($0.id) }
                .map { resolve($0, depth: depth + 1, trail: nextTrail) }
            var subjects = Set(group.subjects)
            for child in children {
                subjects.formUnion(child.resolvedSubjects)
            }
            return SubjectGroupNode(
                group: group,
                depth: depth,
                children: children,
                resolvedSubjects: subjects.sorted()
            )
        }

        return roots.map { resolve($0, depth: 0, trail: []) }
    }

    static func flatten(_ nodes: [SubjectGroupNode]) -> [SubjectGroupNode] {
        var out: [SubjectGroupNode] = []
        func walk(_ list: [SubjectGroupNode]) {
            for node in list {
                out.append(node)
                walk(node.children)
            }
        }
        walk(nodes)
        return out
    }

    /// True when `nodeId` is `candidateParentId` or lives below it, so a folder can
    /// never be moved into itself or one of its own descendants.
    static func isDescendantOrSelf(
        _ groups: [SubjectGroup],
        candidateParentId: String?,
        nodeId: String
    ) -> Bool {
        guard let candidateParentId else { return false }
        if candidateParentId == nodeId { return true }
        var parentOf: [String: String?] = [:]
        for group in groups {
            parentOf[group.id] = group.parentId
        }
        var visited: Set<String> = []
        var cursor: String? = candidateParentId
        while let current = cursor {
            if current == nodeId { return true }
            if visited.contains(current) { return false }
            visited.insert(current)
            cursor = parentOf[current] ?? nil
        }
        return false
    }

    /// The parent options offered by the group editor, indented by depth.
    static func parentCandidates(
        _ groups: [SubjectGroup],
        excluding nodeId: String?
    ) -> [SubjectGroupNode] {
        let flat = flatten(build(groups))
        guard let nodeId else { return flat }
        return flat.filter { !isDescendantOrSelf(groups, candidateParentId: $0.id, nodeId: nodeId) }
    }
}
