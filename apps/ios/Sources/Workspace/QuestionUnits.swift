import Foundation

/// One question inside the session order.
struct QuestionUnitItem: Identifiable {
    let sessionIndex: Int
    let question: QuestionCard

    var id: Int { sessionIndex }
}

/// Questions that share a vignette travel together as one unit, which is what the
/// runner renders on a single page and what the right-hand list selects between.
struct QuestionUnit: Identifiable {
    let id: String
    let groupId: String?
    let group: QuestionGroup?
    let subject: String
    let examSetId: String?
    let examYear: Int?
    let examTitle: String?
    let items: [QuestionUnitItem]

    var firstIndex: Int { items.first?.sessionIndex ?? 0 }
    var questionNumbers: [Int] {
        items.map { item in
            item.question.questionNo.map(Int.init) ?? item.sessionIndex + 1
        }
    }
}

struct QuestionUnitExamBucket: Identifiable {
    let key: String
    let label: String
    let units: [QuestionUnit]

    var id: String { key }
}

struct QuestionUnitSubjectBucket: Identifiable {
    let subject: String
    let exams: [QuestionUnitExamBucket]

    var id: String { subject }
}

/// Unit grouping and sidebar bucketing for the session runner.
enum QuestionUnits {
    static func build(
        questions: [QuestionCard],
        groups: [String: QuestionGroup] = [:],
        examSets: [String: ExamSet] = [:]
    ) -> [QuestionUnit] {
        var units: [QuestionUnit] = []
        var unitIndexByGroup: [String: Int] = [:]

        for (idx, question) in questions.enumerated() {
            if let groupId = question.questionGroupId, let existing = unitIndexByGroup[groupId] {
                units[existing] = QuestionUnit(
                    id: units[existing].id,
                    groupId: groupId,
                    group: units[existing].group,
                    subject: units[existing].subject,
                    examSetId: units[existing].examSetId,
                    examYear: units[existing].examYear,
                    examTitle: units[existing].examTitle,
                    items: units[existing].items + [QuestionUnitItem(sessionIndex: idx, question: question)]
                )
                continue
            }

            let examSet = question.examSetId.flatMap { examSets[$0] }
            let unit = QuestionUnit(
                id: question.questionGroupId.map { "group:\($0)" } ?? "q:\(question.id):\(idx)",
                groupId: question.questionGroupId,
                group: question.questionGroupId.flatMap { groups[$0] },
                subject: question.subject,
                examSetId: question.examSetId,
                examYear: examSet?.examYear.map(Int.init),
                examTitle: examSet?.title,
                items: [QuestionUnitItem(sessionIndex: idx, question: question)]
            )
            if let groupId = question.questionGroupId {
                unitIndexByGroup[groupId] = units.count
            }
            units.append(unit)
        }

        return units
    }

    static func grouped(
        _ units: [QuestionUnit],
        ungroupedExamLabel: String
    ) -> [QuestionUnitSubjectBucket] {
        var subjectOrder: [String] = []
        var bySubject: [String: [String: QuestionUnitExamBucket]] = [:]

        for unit in units {
            if bySubject[unit.subject] == nil {
                bySubject[unit.subject] = [:]
                subjectOrder.append(unit.subject)
            }
            let examKey: String = unit.examSetId ?? {
                if let year = unit.examYear { return "year:\(year)" }
                return "__general__"
            }()
            let examLabel = unit.examYear.map(String.init) ?? unit.examTitle ?? ungroupedExamLabel
            var exams = bySubject[unit.subject] ?? [:]
            if var bucket = exams[examKey] {
                bucket = QuestionUnitExamBucket(key: bucket.key, label: bucket.label, units: bucket.units + [unit])
                exams[examKey] = bucket
            } else {
                exams[examKey] = QuestionUnitExamBucket(key: examKey, label: examLabel, units: [unit])
            }
            bySubject[unit.subject] = exams
        }

        return subjectOrder.compactMap { subject in
            guard let exams = bySubject[subject] else { return nil }
            return QuestionUnitSubjectBucket(
                subject: subject,
                exams: exams.values.sorted { $0.key < $1.key }
            )
        }
    }

    static func unitIndex(forSessionIndex index: Int, in units: [QuestionUnit]) -> Int {
        units.firstIndex { unit in
            unit.items.contains { $0.sessionIndex == index }
        } ?? 0
    }
}

/// The five-way confidence control from the runner footer.
///
/// The store only knows three confidences, so two of the five levels fold into a
/// neighbouring level and mark the missing one with an error tag instead.
enum Confidence5: String, CaseIterable, Identifiable {
    case certain
    case fairlySure = "fairly_sure"
    case hesitant
    case unfamiliar
    case guessed

    var id: String { rawValue }

    var core: Confidence {
        switch self {
        case .certain, .fairlySure: return .certain
        case .hesitant, .unfamiliar: return .split
        case .guessed: return .guessed
        }
    }

    var impliedErrorTag: String? {
        switch self {
        case .unfamiliar: return "concept_gap"
        default: return nil
        }
    }

    static func from(confidence: Confidence, errorTags: [String]) -> Confidence5 {
        switch confidence {
        case .guessed: return .guessed
        case .split: return errorTags.contains("concept_gap") ? .unfamiliar : .hesitant
        case .certain: return .certain
        }
    }
}
