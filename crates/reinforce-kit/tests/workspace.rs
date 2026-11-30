//! End-to-end workspace behaviour: init, check, build and real owner imports.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use reinforce_core::Database;
use reinforce_core::content::ContentBlock;
use reinforce_core::content_store;
use support::*;

fn assert_uuidv7(id: &str) {
    let uuid = uuid::Uuid::parse_str(id).expect("id is a UUID");
    assert_eq!(uuid.get_version_num(), 7, "id {id} is not UUIDv7");
    reinforce_core::KnowledgeCardId::from_str(id).expect("core accepts the id as UUIDv7");
}

#[test]
fn init_creates_the_layout_and_never_overwrites() {
    let directory = tempdir("init");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");

    for relative in [
        "reinforce-workspace.toml",
        "sources",
        "parsed",
        "assets",
        ".kit",
        "content/resources",
        "content/anchors",
        "content/cards",
        "content/notes",
        "content/exam_sets",
        "content/groups",
        "content/questions",
        "content/edges",
    ] {
        assert!(workspace.join(relative).exists(), "missing {relative}");
    }
    let manifest =
        fs::read_to_string(workspace.join("reinforce-workspace.toml")).expect("manifest");
    assert!(manifest.contains("format = 1"));
    assert!(manifest.contains("subject = \"physiology\""));

    // A second init must leave the manifest byte-for-byte unchanged.
    let before = fs::read(workspace.join("reinforce-workspace.toml")).expect("read manifest");
    let output = run(&workspace, &["init", ".", "--subject", "ignored", "--json"]);
    assert!(output.status.success());
    let json = stdout_json(&output);
    assert_eq!(json["created"], false);
    let after = fs::read(workspace.join("reinforce-workspace.toml")).expect("read manifest");
    assert_eq!(before, after);
}

#[test]
fn check_accepts_every_entity_and_block_kind() {
    let directory = tempdir("check");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    write_fixture(&workspace);

    let output = run(&workspace, &["check", ".", "--json"]);
    assert_eq!(output.status.code(), Some(0), "check: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["ok"], true);
    assert_eq!(json["source"], "workspace");
    assert_eq!(json["stats"]["operations"], 20);
    for (kind, count) in [
        ("resource", 3),
        ("anchor", 2),
        ("card", 4),
        ("note", 1),
        ("exam_set", 1),
        ("group", 1),
        ("question", 3),
        ("edge", 5),
    ] {
        assert_eq!(
            json["stats"]["entities"][kind], count,
            "entity count for {kind}"
        );
    }
    assert_eq!(json["stats"]["unsure_markers"]["〔待核對〕"], 1);
    assert_eq!(json["stats"]["unsure_markers"]["[unsure]"], 1);
    assert_eq!(json["stats"]["answer_sources"]["original_authored"], 2);
    assert_eq!(json["stats"]["answer_sources"]["inferred"], 1);
    assert_eq!(json["stats"]["assets"]["uploaded"], 2);
    assert_eq!(json["stats"]["assets"]["metadata_only"], 1);
    assert_eq!(json["stats"]["exam_sets"][0]["key"], "membrane-quiz");
    assert_eq!(json["stats"]["exam_sets"][0]["expected"], 2);
    assert_eq!(json["stats"]["exam_sets"][0]["actual"], 2);
    assert_eq!(json["warnings"].as_array().expect("warnings").len(), 0);
}

#[test]
fn check_and_build_paths_stay_relative_for_relative_and_linked_workspaces() {
    let directory = tempdir("path-spellings");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    write_fixture(&workspace);
    fs::copy(
        workspace.join("assets/paper.pdf"),
        workspace.join("assets/orphan.pdf"),
    )
    .expect("orphan asset");
    let sibling = directory.path().join("sibling");
    fs::create_dir(&sibling).expect("sibling directory");
    let linked = directory.path().join("linked");
    link_dir(&workspace, &linked);

    let spellings: Vec<(&Path, &str)> = vec![
        (directory.path(), "./ws"),
        (sibling.as_path(), "../ws"),
        (directory.path(), "./linked"),
    ];
    let mut bundles = Vec::new();
    for (index, (current, spelling)) in spellings.into_iter().enumerate() {
        let checked = run(current, &["check", spelling, "--json"]);
        assert_eq!(
            checked.status.code(),
            Some(0),
            "check {spelling}: {checked:?}"
        );
        let json = stdout_json(&checked);
        assert_eq!(json["ok"], true, "{json}");
        assert_diagnostic_paths(&json, "check");
        assert_eq!(json["warnings"][0]["file"], "assets/orphan.pdf", "{json}");
        let unreferenced = json["stats"]["assets"]["unreferenced"][0]
            .as_str()
            .expect("unreferenced asset");
        assert_display_path(unreferenced, "unreferenced asset");
        assert_eq!(unreferenced, "assets/orphan.pdf");

        let out = directory.path().join(format!("out-{index}"));
        let built = run(
            current,
            &[
                "build",
                spelling,
                "--out",
                out.to_str().expect("out path"),
                "--json",
            ],
        );
        assert_eq!(built.status.code(), Some(0), "build {spelling}: {built:?}");
        let json = stdout_json(&built);
        assert_eq!(json["ok"], true, "{json}");
        assert_diagnostic_paths(&json, "build");
        assert_eq!(json["warnings"][0]["file"], "assets/orphan.pdf", "{json}");
        bundles.push(fs::read(out.join("bundle.jsonl")).expect("bundle"));
    }
    assert_eq!(bundles[0], bundles[1]);
    assert_eq!(
        bundles[0], bundles[2],
        "a linked workspace must build the same bundle"
    );
    unlink_dir(&linked);
}

#[test]
fn check_and_build_errors_stay_relative_through_a_linked_workspace() {
    let directory = tempdir("path-errors");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    write_fixture(&workspace);
    fs::write(
        workspace.join("content/cards/broken.toml"),
        "title = \"Broken\"\ncolr = \"red\"\n",
    )
    .expect("broken entity");
    let linked = directory.path().join("linked");
    link_dir(&workspace, &linked);
    let out = directory.path().join("out");
    let out = out.to_str().expect("out path");

    for command in ["check", "build"] {
        let mut args = vec![command, "./linked"];
        if command == "build" {
            args.extend(["--out", out]);
        }
        args.push("--json");
        let output = run(directory.path(), &args);
        assert_eq!(output.status.code(), Some(1), "{command}: {output:?}");
        let json = stdout_json(&output);
        assert_eq!(json["ok"], false, "{json}");
        assert_diagnostic_paths(&json, command);
        assert!(
            json["errors"]
                .as_array()
                .expect("errors")
                .iter()
                .any(|error| error["file"] == "content/cards/broken.toml"
                    && error["field"] == "colr"),
            "{command} must locate the broken entity relative to the workspace: {json}"
        );
    }
    unlink_dir(&linked);
}

#[test]
fn build_is_byte_identical_across_paths_and_kit_removal() {
    let directory = tempdir("determinism");
    let first = directory.path().join("first");
    init_workspace(&first, "physiology");
    write_fixture(&first);
    let first_out = directory.path().join("out-first");
    let output = build(&first, &first_out);
    assert!(output.status.success(), "build: {output:?}");
    let bytes = fs::read(first_out.join("bundle.jsonl")).expect("read bundle");

    // Move the workspace: same manifest, same content, different absolute path.
    let second = directory.path().join("second");
    copy_dir(&first, &second);
    let second_out = directory.path().join("out-second");
    assert!(build(&second, &second_out).status.success());
    assert_eq!(
        bytes,
        fs::read(second_out.join("bundle.jsonl")).expect("read bundle"),
        "a workspace moved on disk must build the same bundle"
    );

    // Deleting .kit only loses sync state, never ids.
    fs::remove_dir_all(second.join(".kit")).expect("remove .kit");
    let third_out = directory.path().join("out-third");
    assert!(build(&second, &third_out).status.success());
    assert_eq!(
        bytes,
        fs::read(third_out.join("bundle.jsonl")).expect("read bundle"),
        "deleting .kit must not change the bundle"
    );

    let lines = bundle_lines(&first_out);
    assert_eq!(lines.len(), 20);
    let manifest = fs::read_to_string(first.join("reinforce-workspace.toml")).expect("manifest");
    let created_at = manifest
        .lines()
        .find_map(|line| line.strip_prefix("created_at = \""))
        .and_then(|value| value.strip_suffix('"'))
        .expect("workspace created_at");
    for line in &lines {
        if line["op"] == "resource" {
            let data = line["data"].as_object().expect("resource data");
            assert!(!data.contains_key("id"), "resource operations omit id");
            assert_eq!(data["created_at"], created_at);
            let reference = line["temp_ref"].as_str().expect("resource temp_ref");
            assert!(
                reference.starts_with("$r_")
                    && reference[3..]
                        .chars()
                        .all(|character| character.is_ascii_hexdigit()),
                "resource references must be ASCII content aliases, got {reference}"
            );
            continue;
        }
        let data = line["data"].as_object().expect("entity data");
        assert_uuidv7(data["id"].as_str().expect("entity id"));
        if matches!(
            line["op"].as_str(),
            Some("knowledge_card" | "question_card")
        ) {
            assert_eq!(
                data["verification"], "unchecked",
                "agent output always starts unchecked"
            );
        }
        if let Some(stamp) = data.get("created_at") {
            assert_eq!(stamp, created_at, "created_at uses the workspace stamp");
        }
        if let Some(stamp) = data.get("updated_at") {
            assert_eq!(stamp, created_at, "updated_at uses the workspace stamp");
        }
    }
    let figure = lines
        .iter()
        .find(|line| line["op"] == "resource" && line["data"]["kind"] == "image")
        .expect("image resource");
    assert_eq!(figure["data"]["width"], 4);
    assert_eq!(figure["data"]["height"], 2);
    let cards = fs::read_dir(first_out.join("assets")).expect("assets");
    let shards: Vec<PathBuf> = cards
        .map(|entry| entry.expect("asset entry").path())
        .filter(|path| path.is_dir())
        .collect();
    assert_eq!(shards.len(), 2, "two uploaded image assets in two shards");
    for shard in shards {
        for file in fs::read_dir(shard).expect("shard") {
            let file = file.expect("shard file").path();
            let digest = file.file_name().expect("file name").to_string_lossy();
            let prefix = file
                .parent()
                .and_then(|parent| parent.file_name())
                .expect("shard name")
                .to_string_lossy();
            assert_eq!(digest.len(), 64);
            assert_eq!(
                prefix,
                &digest[..2],
                "assets live under their digest prefix"
            );
        }
    }
    assert!(!first_out.join("assets").join("paper.pdf").exists());
}

#[test]
fn namespace_and_key_changes_change_ids() {
    let directory = tempdir("ids");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    write_fixture(&workspace);
    let out = directory.path().join("out");
    assert!(build(&workspace, &out).status.success());
    let baseline = line_ids(&out);

    // Changing the namespace changes every deterministic id.
    let renamed_ns = directory.path().join("ns");
    copy_dir(&workspace, &renamed_ns);
    let manifest_path = renamed_ns.join("reinforce-workspace.toml");
    let manifest = fs::read_to_string(&manifest_path).expect("manifest");
    let replaced: Vec<String> = manifest
        .lines()
        .map(|line| {
            if line.starts_with("namespace = ") {
                "namespace = \"01a21714-c98d-7b1d-92e4-b2d361f54d7f\"".to_owned()
            } else {
                line.to_owned()
            }
        })
        .collect();
    fs::write(&manifest_path, replaced.join("\n")).expect("write manifest");
    let ns_out = directory.path().join("out-ns");
    assert!(build(&renamed_ns, &ns_out).status.success());
    let namespace_ids = line_ids(&ns_out);
    for (title, id) in &baseline {
        assert_ne!(
            namespace_ids.get(title),
            Some(id),
            "id for {title} must change with the namespace"
        );
    }

    // Renaming one key changes only that entity's id.
    let renamed_key = directory.path().join("key");
    copy_dir(&workspace, &renamed_key);
    fs::rename(
        renamed_key.join("content/cards/extra.toml"),
        renamed_key.join("content/cards/extra-renamed.toml"),
    )
    .expect("rename entity");
    let key_out = directory.path().join("out-key");
    assert!(build(&renamed_key, &key_out).status.success());
    let key_ids = line_ids(&key_out);
    for (title, id) in &baseline {
        if title == "Extra card" {
            assert_ne!(
                key_ids.get(title),
                Some(id),
                "renamed key must change its id"
            );
        } else {
            assert_eq!(
                key_ids.get(title),
                Some(id),
                "unchanged key {title} keeps its id"
            );
        }
    }
}

#[test]
fn unreferenced_assets_only_warn() {
    let directory = tempdir("unreferenced");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    write_fixture(&workspace);
    fs::copy(
        workspace.join("assets/paper.pdf"),
        workspace.join("assets/orphan.pdf"),
    )
    .expect("copy orphan asset");

    let output = run(&workspace, &["check", ".", "--json"]);
    assert_eq!(output.status.code(), Some(0), "warnings stay non-fatal");
    let json = stdout_json(&output);
    let warnings = json["warnings"].as_array().expect("warnings");
    assert_eq!(warnings.len(), 1, "one unreferenced asset: {json}");
    assert_eq!(warnings[0]["file"], "assets/orphan.pdf");
    assert_eq!(
        json["stats"]["assets"]["unreferenced"][0],
        "assets/orphan.pdf"
    );
}

#[test]
fn human_messages_go_to_stderr_and_json_to_stdout() {
    let directory = tempdir("streams");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    write_fixture(&workspace);

    let human = run(&workspace, &["check", "."]);
    assert!(human.status.success());
    assert!(
        human.stdout.is_empty(),
        "human runs keep stdout free: {:?}",
        String::from_utf8_lossy(&human.stdout)
    );
    assert!(String::from_utf8_lossy(&human.stderr).contains("reinforce-kit check:"));

    let json = run(&workspace, &["check", ".", "--json"]);
    let _ = stdout_json(&json);
    assert!(
        json.stderr.is_empty(),
        "--json keeps stderr free: {:?}",
        String::from_utf8_lossy(&json.stderr)
    );
}

#[tokio::test]
async fn owner_import_twice_keeps_every_row_and_blob() {
    let directory = tempdir("import");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    write_fixture(&workspace);
    let bundle = directory.path().join("bundle");
    let output = build(&workspace, &bundle);
    assert!(output.status.success(), "build: {output:?}");

    let db = directory.path().join("reinforce.db");
    let blobs = directory.path().join("blobs");
    import_owner(&bundle, &db, &blobs).await;
    let first_counts = table_counts(&db);
    let first_ids = table_ids(&db);
    for (table, expected) in [
        ("resources", 3),
        ("anchors", 2),
        ("knowledge_cards", 4),
        ("notes", 1),
        ("exam_sets", 1),
        ("question_groups", 1),
        ("question_cards", 3),
        ("edges", 5),
    ] {
        assert_eq!(
            first_counts
                .iter()
                .find(|(name, _)| name == table)
                .map(|(_, count)| *count),
            Some(expected),
            "row count after first import for {table}"
        );
    }

    import_owner(&bundle, &db, &blobs).await;
    assert_eq!(
        table_counts(&db),
        first_counts,
        "second import is idempotent"
    );
    assert_eq!(table_ids(&db), first_ids, "ids survive re-import");

    for line in bundle_lines(&bundle) {
        if line["op"] != "resource" || line["data"]["kind"] != "image" {
            continue;
        }
        let digest = line["data"]["sha256"].as_str().expect("sha256");
        let blob = blobs.join(&digest[..2]).join(digest);
        assert!(blob.is_file(), "image blob {} is missing", blob.display());
    }
    let pdf = bundle_lines(&bundle)
        .into_iter()
        .find(|line| line["op"] == "resource" && line["data"]["kind"] == "pdf")
        .expect("pdf resource");
    let pdf_digest = pdf["data"]["sha256"].as_str().expect("pdf sha256");
    assert!(
        !blobs.join(&pdf_digest[..2]).join(pdf_digest).exists(),
        "upload = false resources must stay metadata only"
    );
}

#[tokio::test]
async fn dollar_text_round_trips_through_check_build_and_import() {
    let directory = tempdir("dollar-e2e");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "mathematics");
    write_fixture(&workspace);

    let mutate = |relative: &str, pairs: &[(&str, &str)]| {
        let path = workspace.join(relative);
        let mut body = fs::read_to_string(&path).expect("read entity");
        for (from, to) in pairs {
            let next = body.replace(from, to);
            assert_ne!(body, next, "{relative} must contain {from:?}");
            body = next;
        }
        fs::write(&path, body).expect("write entity");
    };
    mutate(
        "content/cards/basics.toml",
        &[
            (
                "title = \"Membrane basics\"",
                "title = \"$$E=mc^2$$ card title\"",
            ),
            (
                "The membrane is a lipid bilayer.〔待核對〕",
                "$x^2$ is positive. A price of $100 is not a reference.〔待核對〕",
            ),
        ],
    );
    mutate(
        "content/exam_sets/membrane-quiz.toml",
        &[("title = \"Membrane quiz\"", "title = \"$100 exam title\"")],
    );
    mutate(
        "content/questions/q1.toml",
        &[
            (
                "Which layer faces the cytosol?",
                "$x^2$ stems may start with math.",
            ),
            (
                "content = \"The outer leaflet only\"",
                "content = \"$100 option A\"\nexplanation = \"$$E=mc^2$$ explains option A\"",
            ),
        ],
    );
    mutate(
        "content/questions/q2.toml",
        &[
            ("answer = [\"osmosis\"]", "answer = [\"$100\"]"),
            (
                "accepted_answers = [[\"osmosis\"], [\"water diffusion\"]]",
                "accepted_answers = [[\"$100\"], [\"$$E=mc^2$$\"]]",
            ),
            (
                "Water crosses the bilayer by osmosis.",
                "$$E=mc^2$$ is the explanation.",
            ),
            ("alt = \"Membrane sketch\"", "alt = \"$$E=mc^2$$ sketch\""),
        ],
    );

    let output = run(&workspace, &["check", ".", "--json"]);
    assert_eq!(output.status.code(), Some(0), "check: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["ok"], true, "dollar text is not a reference: {json}");

    let bundle = directory.path().join("bundle");
    let output = build(&workspace, &bundle);
    assert!(output.status.success(), "build: {output:?}");
    let lines = bundle_lines(&bundle);

    let card_id = lines
        .iter()
        .find(|line| line["data"]["title"] == "$$E=mc^2$$ card title")
        .and_then(|line| line["data"]["id"].as_str())
        .expect("card id");
    let exam_id = lines
        .iter()
        .find(|line| line["data"]["title"] == "$100 exam title")
        .and_then(|line| line["data"]["id"].as_str())
        .expect("exam set id");
    let question_id = lines
        .iter()
        .find(|line| line["data"]["answer"][0] == "$100")
        .and_then(|line| line["data"]["id"].as_str())
        .expect("question id");
    let option_question_id = lines
        .iter()
        .find(|line| line["data"]["options"][0]["content"] == "$100 option A")
        .and_then(|line| line["data"]["id"].as_str())
        .expect("option question id");

    let db = directory.path().join("reinforce.db");
    let blobs = directory.path().join("blobs");
    import_owner(&bundle, &db, &blobs).await;

    let database = Database::open(&db).expect("open database");
    let connection = database.connection();
    let card =
        content_store::get_knowledge_card(connection, &card_id.parse().expect("card id parses"))
            .expect("read card")
            .expect("card row");
    assert_eq!(card.title, "$$E=mc^2$$ card title");
    match &card.blocks[0] {
        ContentBlock::Markdown { text } => assert_eq!(
            text,
            "$x^2$ is positive. A price of $100 is not a reference.〔待核對〕\n"
        ),
        other => panic!("unexpected first block: {other:?}"),
    }

    let exam =
        content_store::get_exam_set(connection, &exam_id.parse().expect("exam set id parses"))
            .expect("read exam set")
            .expect("exam set row");
    assert_eq!(exam.title, "$100 exam title");

    let question = content_store::get_question_card(
        connection,
        &question_id.parse().expect("question id parses"),
    )
    .expect("read question")
    .expect("question row");
    assert_eq!(question.answer, vec!["$100".to_owned()]);
    assert_eq!(
        question.accepted_answers,
        vec![vec!["$100".to_owned()], vec!["$$E=mc^2$$".to_owned()]]
    );
    match &question.stem_blocks[0] {
        ContentBlock::Image { alt, .. } => assert_eq!(alt, "$$E=mc^2$$ sketch"),
        other => panic!("unexpected stem block: {other:?}"),
    }
    match &question.explanation_blocks[0] {
        ContentBlock::Markdown { text } => {
            assert_eq!(text, "$$E=mc^2$$ is the explanation.")
        }
        other => panic!("unexpected explanation block: {other:?}"),
    }

    let option_question = content_store::get_question_card(
        connection,
        &option_question_id
            .parse()
            .expect("option question id parses"),
    )
    .expect("read option question")
    .expect("option question row");
    match &option_question.stem_blocks[0] {
        ContentBlock::Markdown { text } => {
            assert_eq!(text, "$x^2$ stems may start with math.")
        }
        other => panic!("unexpected option stem block: {other:?}"),
    }
    assert_eq!(option_question.options[0].content, "$100 option A");
    assert_eq!(
        option_question.options[0].explanation.as_deref(),
        Some("$$E=mc^2$$ explains option A")
    );
}

#[test]
fn nfd_file_names_and_references_normalize_to_nfc() {
    const NFC: &str = "café-が";
    const NFD: &str = "cafe\u{301}-か\u{3099}";

    let directory = tempdir("nfd");
    let composed = directory.path().join("composed");
    init_workspace(&composed, "physiology");
    write_fixture(&composed);

    // Rename the unreferenced extra card to a composed name, then reference it
    // once with the composed and once with the decomposed spelling.
    fs::rename(
        composed.join("content/cards/extra.toml"),
        composed.join(format!("content/cards/{NFC}.toml")),
    )
    .expect("rename card to NFC");
    let note = composed.join("content/notes/overview.toml");
    let mut body = fs::read_to_string(&note).expect("read note");
    body.push_str(&format!(
        "\n[[outline.children.children]]\ntype = \"card_ref\"\ncard_id = \"$card/{NFC}\"\n\n[[outline.children.children]]\ntype = \"card_ref\"\ncard_id = \"$card/{NFD}\"\n"
    ));
    fs::write(&note, body).expect("write note");

    let output = run(&composed, &["check", ".", "--json"]);
    assert_eq!(output.status.code(), Some(0), "composed check: {output:?}");
    let composed_out = directory.path().join("out-composed");
    assert!(build(&composed, &composed_out).status.success());
    let composed_id = bundle_lines(&composed_out)
        .into_iter()
        .find(|line| line["data"]["title"] == "Extra card")
        .and_then(|line| line["data"]["id"].as_str().map(str::to_owned))
        .expect("composed card id");
    assert_uuidv7(&composed_id);

    // Recreate the same workspace with a decomposed file name. APFS keeps the
    // spelling the file was created with; ext4 does as well.
    let decomposed = directory.path().join("decomposed");
    copy_dir(&composed, &decomposed);
    let composed_path = decomposed.join(format!("content/cards/{NFC}.toml"));
    let decomposed_path = decomposed.join(format!("content/cards/{NFD}.toml"));
    let card = fs::read(&composed_path).expect("read composed card");
    fs::remove_file(&composed_path).expect("remove composed card");
    fs::write(&decomposed_path, card).expect("write decomposed card");
    let stored: Vec<String> = fs::read_dir(decomposed.join("content/cards"))
        .expect("cards dir")
        .map(|entry| {
            entry
                .expect("card entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        stored.contains(&format!("{NFD}.toml")),
        "the decomposed file name must reach the scanner: {stored:?}"
    );

    let output = run(&decomposed, &["check", ".", "--json"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "decomposed check: {output:?}"
    );
    let decomposed_out = directory.path().join("out-decomposed");
    assert!(build(&decomposed, &decomposed_out).status.success());
    let decomposed_id = bundle_lines(&decomposed_out)
        .into_iter()
        .find(|line| line["data"]["title"] == "Extra card")
        .and_then(|line| line["data"]["id"].as_str().map(str::to_owned))
        .expect("decomposed card id");
    assert_uuidv7(&decomposed_id);
    assert_eq!(
        decomposed_id, composed_id,
        "NFD and NFC file names must share one id"
    );
}

#[test]
fn unicode_keys_build_safe_aliases_and_references() {
    let directory = tempdir("unicode");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    write_fixture(&workspace);
    fs::rename(
        workspace.join("content/cards/extra.toml"),
        workspace.join("content/cards/細胞膜.toml"),
    )
    .expect("rename to a Unicode key");

    let output = run(&workspace, &["check", ".", "--json"]);
    assert_eq!(output.status.code(), Some(0), "check: {output:?}");
    let out = directory.path().join("out");
    assert!(build(&workspace, &out).status.success());
    let lines = bundle_lines(&out);
    assert!(lines.iter().any(|line| {
        line["data"]["title"] == "Extra card" && line["data"]["id"].as_str().is_some()
    }));
    for line in lines {
        if line["op"] == "resource" {
            let reference = line["temp_ref"].as_str().expect("temp_ref");
            assert!(
                reference[1..]
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric()
                        || character == '_'
                        || character == '-'),
                "temp_ref {reference} must satisfy the bundle format"
            );
        }
    }
}
