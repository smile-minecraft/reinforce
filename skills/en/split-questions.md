# Splitting a page into reviewable questions

Goal: turn each item on a source page into its own crop, check the crops first, and only then write content. Never invent a stem or an answer.

## Workflow

1. Render the page. For a PDF, record the page `MediaBox` size and `/Rotate`; the crop command needs both and does not rasterise PDFs itself.
2. Frame one item at a time in displayed page coordinates. Values in `0..=1` are normalised; larger values are units of the displayed page.
3. Build a contact sheet immediately. Each cell carries an index that follows the order of `--input`.
4. Write the crop and the question into the workspace only after the sheet looks right, then run `check`.

## Commands

```sh
# Crop one item from a 60x40 page render
reinforce-kit crop --input page.png --out crop-a.png \
  --page 2 --bbox '0.1,0.1,0.6,0.6' --page-size 60x40 --json

# Rotated page: /Rotate 90, still using coordinates as the reader sees them
reinforce-kit crop --input page.png --out crop-rotated.png \
  --page 1 --bbox '0,0,0.5,0.5' --page-size 60x40 --rotate 90 --json

# Review two crops together
reinforce-kit sheet --input crop-a.png --input crop-rotated.png \
  --out sheet.png --columns 2 --json

# Validate after writing the content files
reinforce-kit check <workspace> --json
```

The crop JSON reports `source_box` in the original render plus `output_width` and `output_height`. Read those fields before adjusting a bbox; do not guess from the contact sheet alone.

## Stop conditions

- The render's aspect ratio disagrees with the page box: `crop` exits 3. Render the page again.
- A bbox is outside the page, inverted, or empty: fix the coordinates.
- A contact-sheet cell is blank, clipped, or contains two items: reframe from the source page instead of patching the text.
