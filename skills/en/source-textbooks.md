# Working with source textbooks

Goal: collect page evidence from licensed material, keep page numbers and geometry, and keep textbook content out of the skill files.

## Workflow

1. Use only material you are allowed to use. Fill `license` and `attribution_notice` in the resource entity with the real values; never invent a licence.
2. Record both the render size and the source page's `MediaBox` and `/Rotate`. `crop --page-size` takes the unrotated size; `--rotate` takes the `/Rotate` value; the bbox still uses the reader's coordinates.
3. Review many crops with `sheet` before accepting their order or edges.
4. For interactive pins, provide marker coordinates or mask boxes and run `pins`. The overlay image must have exactly the same pixel dimensions as the base; otherwise the command exits 1 and names both sizes.

## Commands

```sh
reinforce-kit crop --input page.png --out crop-a.png \
  --page 2 --bbox '20,10,40,30' --page-size 60x40 --json

reinforce-kit sheet --input crop-a.png --out sheet.png --columns 1 --json

reinforce-kit pins --markers markers.json \
  --base-image page.png --overlay-image page.png \
  --base-id 01a21714-c98c-7bfe-8cf8-a60b84573f56 \
  --overlay-id 01a21714-c98c-78d5-8550-3d0928b9c9d1 --json
```

`markers.json` may be an array or an object with a `pins` array. Each marker needs `term_primary` and either `x`/`y` or `rect`. Values in `0..=1` are normalised; larger values are base-image pixels. The resulting block passes `reinforce-core` reference validation. On a size mismatch, `errors[0].field` is `overlay_resource_id`.

## Do not

- Paste copyrighted page text, solutions, or full-page images into skill files, examples, or commit messages.
- Describe an imported source as original unless it truly is. Keep unclear provenance in draft status.
- Scale a mismatched overlay into place. Realign the markers or regenerate the overlay at the base size.
