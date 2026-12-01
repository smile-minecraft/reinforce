# PDF fixtures for the parsing engines

These four PDFs are written from scratch for this repository. None of them comes
from a textbook, an exam bank or any other published source: the prose, the
questions and the figures were written for these fixtures, and the figures are
drawn shapes rather than copies of a diagram.

They exist because the pinned OCR engines cannot run in CI (they need Python, a
gigabyte of wheels and hundreds of megabytes of model files), so the real
end-to-end check — install the engine in an isolated root, cut the network and
parse a self-made Chinese document — is a manual step. These files make that
step reproducible on any machine.

| File | Shape | What it exercises |
| --- | --- | --- |
| `chinese-scanned.pdf` | two A4 pages, every page a 150 dpi image, no text layer | OCR of Simplified Chinese, including a title, a question stem, four options and a caption inside the page image |
| `chinese-mixed.pdf` | two A4 pages with a real text layer and an embedded PNG figure on page 1 | the text-layer path plus a block image inside a page that does have text |
| `chinese-table.pdf` | one page, a bordered table with Chinese cells and a text layer | table detection and cell reconstruction (Docling's TableFormer) |
| `chinese-figure.pdf` | one page, a large drawn figure with a text layer | picture detection: Docling writes the cropped figure into `images/` |

Generation: `chinese-scanned.pdf` and `chinese-figure.pdf` were rendered with
Pillow (text and shapes drawn with `Arial Unicode.ttf` at 150 dpi), then written
as an image-only PDF; `chinese-mixed.pdf` and `chinese-table.pdf` were written
with ReportLab using the same font. Every page was checked with `pdfinfo` and by
eye before it was committed.

Expected results on the machine the design note measured (Apple M4, macOS 26,
sandboxed and fully offline):

* `chinese-scanned.pdf` with `docling`: two pages, `ok = true`, page 1 gives a
  `section_header` for the title, a `text` block for the stem, four `list_item`
  blocks for the options and a `section_header` for the figure caption; about
  25 seconds per page on CPU.
* `chinese-scanned.pdf` with `marker`: two pages, `ok = true`, the title as
  `section_header`, the stem and options merged into one `list_group` block
  (Marker's own reading order), about 4 seconds per page.
* `chinese-table.pdf` with `docling`: one `table` block whose text is the grid
  `藥物\t症狀\t處置 / 氯化鈣\t組織壞死\t立即停止輸注 / 化療藥\t紅腫疼痛\t冷敷並抬高`.
* `chinese-figure.pdf` with `docling`: one `picture` block with
  `images/page-0001-00.png` written next to the document.
* `chinese-scanned.pdf` with `paddleocr-vl`: two pages, `ok = true`, page 1's
  whole text in reading order (title, stem, four options, the figure caption and
  the footer) as one `text` block with `bbox: null`, about 80 seconds per page on
  CPU with a 5.9 GB peak resident set.
* `chinese-table.pdf` with `glm-ocr`: one page, `ok = true`, the table reported as
  as text in the model's own layout, about 2.5 minutes for the page on CPU with
  an 8.2 GB peak resident set.

Both vision-language engines read whole pages, so neither reports coordinates:
the fixtures only check text, block kinds and the exit code for them.
