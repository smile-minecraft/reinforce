//! Authoring helpers driven through the real CLI.

mod support;

use std::fs;

use serde_json::Value;
use support::*;

fn arg(path: &std::path::Path) -> &str {
    path.to_str().expect("UTF-8 path")
}

#[test]
fn crop_uses_page_coordinates_for_different_page_sizes() {
    let directory = tempdir("crop-size");
    let page = directory.path().join("page.png");
    let out = directory.path().join("out.png");
    write_gradient_png(&page, 8, 4);

    let output = run(
        directory.path(),
        &[
            "crop",
            "--input",
            arg(&page),
            "--out",
            arg(&out),
            "--page",
            "3",
            "--bbox",
            "0.25,0.25,0.75,0.75",
            "--page-size",
            "80x40",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "crop failed: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["ok"], true);
    assert_eq!(json["result"]["page"], 3);
    assert_eq!(json["result"]["units"], "normalized");
    assert_eq!(
        json["result"]["source_box"],
        serde_json::json!({"x":2,"y":1,"width":4,"height":2})
    );
    assert_eq!(json["result"]["output_width"], 4);
    assert_eq!(json["result"]["output_height"], 2);
    assert_eq!(png_pixel(&out, 0, 0), image::Rgba([40, 40, 7, 255]));
    assert_eq!(png_pixel(&out, 3, 1), image::Rgba([100, 80, 7, 255]));
}

#[test]
fn crop_maps_and_rotates_a_ninety_degree_page() {
    let directory = tempdir("crop-rotate");
    let page = directory.path().join("page.png");
    let out = directory.path().join("out.png");
    write_gradient_png(&page, 6, 4);

    let output = run(
        directory.path(),
        &[
            "crop",
            "--input",
            arg(&page),
            "--out",
            arg(&out),
            "--page",
            "1",
            "--bbox",
            "0,0,0.5,0.5",
            "--page-size",
            "60x40",
            "--rotate",
            "90",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "crop failed: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["result"]["rotation"], "deg90");
    assert_eq!(json["result"]["displayed_width"], 40.0);
    assert_eq!(json["result"]["displayed_height"], 60.0);
    assert_eq!(
        json["result"]["source_box"],
        serde_json::json!({"x":0,"y":2,"width":3,"height":2})
    );
    assert_eq!(json["result"]["output_width"], 2);
    assert_eq!(json["result"]["output_height"], 3);
    assert_eq!(png_pixel(&out, 0, 0), image::Rgba([0, 120, 7, 255]));
    assert_eq!(png_pixel(&out, 1, 0), image::Rgba([0, 80, 7, 255]));
    assert_eq!(png_pixel(&out, 0, 2), image::Rgba([40, 120, 7, 255]));
    assert_eq!(png_pixel(&out, 1, 2), image::Rgba([40, 80, 7, 255]));
}

#[test]
fn crop_maps_and_rotates_a_two_hundred_seventy_degree_page() {
    let directory = tempdir("crop-rotate-270");
    let page = directory.path().join("page.png");
    let out = directory.path().join("out.png");
    write_gradient_png(&page, 6, 4);

    let output = run(
        directory.path(),
        &[
            "crop",
            "--input",
            arg(&page),
            "--out",
            arg(&out),
            "--page",
            "1",
            "--bbox",
            "0,0,0.5,0.5",
            "--page-size",
            "60x40",
            "--rotate",
            "270",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "crop failed: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["result"]["rotation"], "deg270");
    assert_eq!(json["result"]["displayed_width"], 40.0);
    assert_eq!(json["result"]["displayed_height"], 60.0);
    assert_eq!(
        json["result"]["source_box"],
        serde_json::json!({"x":3,"y":0,"width":3,"height":2})
    );
    assert_eq!(json["result"]["output_width"], 2);
    assert_eq!(json["result"]["output_height"], 3);
    assert_eq!(png_pixel(&out, 0, 0), image::Rgba([100, 0, 7, 255]));
    assert_eq!(png_pixel(&out, 1, 0), image::Rgba([100, 40, 7, 255]));
    assert_eq!(png_pixel(&out, 0, 2), image::Rgba([60, 0, 7, 255]));
    assert_eq!(png_pixel(&out, 1, 2), image::Rgba([60, 40, 7, 255]));
}

#[test]
fn crop_accepts_displayed_page_units_on_a_rotated_page() {
    let directory = tempdir("crop-units");
    let page = directory.path().join("page.png");
    let out = directory.path().join("out.png");
    write_gradient_png(&page, 8, 4);

    let output = run(
        directory.path(),
        &[
            "crop",
            "--input",
            arg(&page),
            "--out",
            arg(&out),
            "--page",
            "2",
            "--bbox",
            "0,0,40,20",
            "--page-size",
            "80x40",
            "--rotate",
            "180",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "crop failed: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["result"]["units"], "page_units");
    assert_eq!(
        json["result"]["source_box"],
        serde_json::json!({"x":4,"y":2,"width":4,"height":2})
    );
    assert_eq!(png_pixel(&out, 0, 0), image::Rgba([140, 120, 7, 255]));
}

#[test]
fn sheet_builds_a_labelled_contact_sheet() {
    let directory = tempdir("sheet");
    let first = directory.path().join("one.png");
    let second = directory.path().join("two.png");
    let out = directory.path().join("sheet.png");
    image::RgbaImage::from_pixel(4, 2, image::Rgba([10, 20, 30, 255]))
        .save(&first)
        .expect("first crop");
    image::RgbaImage::from_pixel(2, 4, image::Rgba([40, 50, 60, 255]))
        .save(&second)
        .expect("second crop");

    let output = run(
        directory.path(),
        &[
            "sheet",
            "--input",
            arg(&first),
            "--input",
            arg(&second),
            "--out",
            arg(&out),
            "--columns",
            "2",
            "--cell-width",
            "40",
            "--cell-height",
            "40",
            "--padding",
            "4",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "sheet failed: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["width"], 80);
    assert_eq!(json["height"], 40);
    assert_eq!(json["cells"][0]["x"], 4);
    assert_eq!(json["cells"][0]["y"], 18);
    assert_eq!(png_pixel(&out, 4, 18), image::Rgba([10, 20, 30, 255]));
    assert_eq!(png_pixel(&out, 44, 18), image::Rgba([40, 50, 60, 255]));
}

#[test]
fn sheet_labels_two_digit_indexes_without_colliding() {
    let directory = tempdir("sheet-two-digits");
    let out = directory.path().join("sheet.png");
    let mut inputs = Vec::new();
    for index in 0..12u8 {
        let path = directory.path().join(format!("crop-{index:02}.png"));
        image::RgbaImage::from_pixel(4, 2, image::Rgba([100 + index * 10, 30 + index, 60, 255]))
            .save(&path)
            .expect("crop image");
        inputs.push(path);
    }

    let mut args: Vec<&str> = vec!["sheet"];
    for path in &inputs {
        args.push("--input");
        args.push(arg(path));
    }
    args.extend([
        "--out",
        arg(&out),
        "--columns",
        "3",
        "--cell-width",
        "40",
        "--cell-height",
        "40",
        "--padding",
        "4",
        "--json",
    ]);

    let output = run(directory.path(), &args);
    assert_eq!(output.status.code(), Some(0), "sheet failed: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["cells"].as_array().expect("cells").len(), 12);
    assert_eq!(json["cells"][10]["index"], 10);

    const CELL: u32 = 40;
    const PADDING: u32 = 4;
    const LABEL_HEIGHT: u32 = 14;
    const LABEL: image::Rgba<u8> = image::Rgba([20, 20, 20, 255]);
    let sheet = image::open(&out).expect("sheet image").to_rgba8();
    let mut labels = vec![Vec::new(); inputs.len()];
    for (x, y, pixel) in sheet.enumerate_pixels() {
        if *pixel != LABEL {
            continue;
        }
        let column = (x / CELL) as usize;
        let row = (y / CELL) as usize;
        let local_x = x % CELL;
        let local_y = y % CELL;
        assert!(
            (PADDING..CELL - PADDING).contains(&local_x),
            "label pixel outside its cell horizontally: {x},{y}"
        );
        assert!(
            (PADDING..PADDING + LABEL_HEIGHT).contains(&local_y),
            "label pixel outside the label row: {x},{y}"
        );
        let index = row * 3 + column;
        assert!(index < labels.len(), "label pixel outside the sheet cells");
        labels[index].push((local_x - PADDING, local_y - PADDING));
    }

    assert!(labels.iter().all(|pixels| !pixels.is_empty()));
    assert_ne!(labels[0], labels[10], "index 10 must not reuse label 0");
    assert!(
        labels[10].len() > labels[0].len(),
        "index 10 must draw both digits"
    );
    assert_ne!(labels[1], labels[11], "index 11 must not reuse label 1");
    assert!(
        labels[11].len() > labels[1].len(),
        "index 11 must draw both digits"
    );
}

fn pins_fixture(
    directory: &tempfile::TempDir,
    overlay_width: u32,
) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let base = directory.path().join("base.png");
    let overlay = directory.path().join("overlay.png");
    let markers = directory.path().join("markers.json");
    image::RgbaImage::from_pixel(4, 2, image::Rgba([200, 200, 200, 255]))
        .save(&base)
        .expect("base image");
    image::RgbaImage::from_pixel(overlay_width, 2, image::Rgba([255, 0, 0, 255]))
        .save(&overlay)
        .expect("overlay image");
    fs::write(
        &markers,
        r#"[
          {"no":1,"x":0.25,"y":0.5,"label_x":0.75,"label_y":0.25,"term_primary":"First"},
          {"no":2,"rect":[2,0,1,2],"term_primary":"Second","linked_card_id":"01a21714-c98d-716e-9b53-ead7c8ee810f"}
        ]"#,
    )
    .expect("markers");
    (base, overlay, markers)
}

#[test]
fn pins_builds_a_core_validated_block_and_rejects_size_mismatch() {
    let directory = tempdir("pins");
    let (base, overlay, markers) = pins_fixture(&directory, 4);
    let output = run(
        directory.path(),
        &[
            "pins",
            "--markers",
            arg(&markers),
            "--base-image",
            arg(&base),
            "--overlay-image",
            arg(&overlay),
            "--base-id",
            "01a21714-c98c-7bfe-8cf8-a60b84573f56",
            "--overlay-id",
            "01a21714-c98c-78d5-8550-3d0928b9c9d1",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "pins failed: {output:?}");
    let json = stdout_json(&output);
    assert_eq!(json["ok"], true);
    assert_eq!(json["validation_errors"], 0);
    assert_eq!(json["block"]["type"], "interactive_pins");
    assert_eq!(json["pins"], 2);
    assert_eq!(json["block"]["pins"][0]["x"], 0.25);
    assert_eq!(json["block"]["pins"][1]["x"], 0.625);
    assert_eq!(json["block"]["pins"][1]["label_x"], 0.8);

    let mismatch = tempdir("pins-mismatch");
    let (base, overlay, markers) = pins_fixture(&mismatch, 8);
    let output = run(
        mismatch.path(),
        &[
            "pins",
            "--markers",
            arg(&markers),
            "--base-image",
            arg(&base),
            "--overlay-image",
            arg(&overlay),
            "--base-id",
            "01a21714-c98c-7bfe-8cf8-a60b84573f56",
            "--overlay-id",
            "01a21714-c98c-78d5-8550-3d0928b9c9d1",
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "size mismatch must fail");
    let json = stdout_json(&output);
    assert_eq!(json["ok"], false);
    assert_eq!(json["errors"][0]["field"], "overlay_resource_id");
    assert!(
        json["errors"][0]["message"]
            .as_str()
            .is_some_and(|message| message.contains("8x2") && message.contains("4x2"))
    );
}

#[test]
fn compare_fails_on_a_changed_answer_but_ignores_rewritten_prose() {
    let directory = tempdir("compare");
    let workspace = directory.path().join("ws");
    init_workspace(&workspace, "physiology");
    write_fixture(&workspace);
    let snapshot_file = directory.path().join("before.json");
    let output = run(
        &workspace,
        &[
            "snapshot",
            "--workspace",
            ".",
            "--out",
            arg(&snapshot_file),
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "snapshot failed: {output:?}");
    let saved = stdout_json(&output);
    assert!(saved["files"].as_u64().is_some_and(|count| count > 0));

    let question = workspace.join("content/questions/q1.toml");
    let original = fs::read_to_string(&question).expect("question");
    fs::write(
        &question,
        original.replace("answer = [\"B\"]", "answer = [\"C\"]"),
    )
    .expect("changed answer");
    let output = run(
        &workspace,
        &[
            "compare",
            "--workspace",
            ".",
            "--snapshot",
            arg(&snapshot_file),
            "--json",
        ],
    );
    assert_eq!(output.status.code(), Some(1), "locked change must fail");
    let json = stdout_json(&output);
    assert_eq!(json["ok"], false);
    assert_eq!(
        json["locked_changes"][0],
        "content/questions/q1.toml:answer"
    );
    assert_eq!(json["errors"][0]["file"], "content/questions/q1.toml");
    assert_eq!(json["errors"][0]["field"], "answer");

    fs::write(&question, &original).expect("restore answer");
    let card = workspace.join("content/cards/basics.toml");
    let card_text = fs::read_to_string(&card).expect("card");
    fs::write(
        &card,
        card_text.replace(
            "The membrane is a lipid bilayer.",
            "The membrane is a bilayer of lipids.",
        ),
    )
    .expect("rewritten prose");
    let output = run(
        &workspace,
        &[
            "compare",
            "--workspace",
            ".",
            "--snapshot",
            arg(&snapshot_file),
            "--json",
        ],
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "prose rewrite is allowed: {output:?}"
    );
    let json: Value = stdout_json(&output);
    assert_eq!(json["ok"], true);
    assert!(
        json["changed_files"]
            .as_array()
            .is_some_and(|files| files.iter().any(|file| file == "content/cards/basics.toml"))
    );
}
