"""Reads a page range with a pinned vision-language model and writes one report.

`reinforce-kit` copies this file into the run directory and starts it with the
Python interpreter of an engine environment it built itself. Everything it
needs comes from argv: the model directory, the source PDF, the page range and
the prompt. It never reads a configuration file and never starts a download.

The model runs in this process only. The report is the same JSON for every
engine: one entry per page with the page size in PDF points and the text the
model produced for the whole page. Block boundaries and block kinds are added by
the Rust side, so both engines are described by one converter.

Any variable that would point a client at a hosted service stops the run before
the weights are loaded. The engine already clears the environment and refuses
such options in argv; this is the last line of the same defence.
"""

import argparse
import json
import os
import sys

# Must stay in step with `engine::vlm::CLOUD_ENV` and the per-engine lists.
CLOUD_VARIABLES = (
    "GLM_API_KEY",
    "GLM_BASE_URL",
    "GLM_OCR_API_KEY",
    "GLM_OCR_BASE_URL",
    "OPENAI_API_KEY",
    "OPENAI_BASE_URL",
    "PADDLEOCR_ACCESS_TOKEN",
    "PADDLEOCR_SERVER_URL",
    "ZAI_API_KEY",
    "ZHIPUAI_API_KEY",
    "ZHIPUAI_BASE_URL",
)

# The transformers class that loads one engine's weights natively. No engine
# here needs `trust_remote_code`: the model files are pinned, but the code that
# runs them is the version in the environment, never the repository.
FAMILIES = {
    "paddleocr-vl": "PaddleOCRVLForConditionalGeneration",
    "glm-ocr": "GlmOcrForConditionalGeneration",
}

REPORT_FORMAT = 1


def refuse_cloud_environment():
    present = [name for name in CLOUD_VARIABLES if os.environ.get(name)]
    if present:
        sys.exit(
            "refusing to parse: "
            + ", ".join(present)
            + " would point the model at a hosted service; reinforce-kit parses locally only"
        )


def page_range(value):
    text = value.strip()
    first, _, last = text.partition("-")
    if not last:
        last = first
    try:
        first_number = int(first)
        last_number = int(last)
    except ValueError:
        raise argparse.ArgumentTypeError(f"`{value}` is not a page range")
    if first_number < 1 or last_number < first_number:
        raise argparse.ArgumentTypeError(f"`{value}` is not a positive, ordered page range")
    return first_number, last_number


def parse_arguments(argv):
    parser = argparse.ArgumentParser(add_help=False, allow_abbrev=False)
    parser.add_argument("--family", required=True)
    parser.add_argument("--models", required=True)
    parser.add_argument("--source", required=True)
    parser.add_argument("--output", required=True)
    parser.add_argument("--pages", required=True, type=page_range)
    parser.add_argument("--dpi", required=True, type=int)
    parser.add_argument("--max-tokens", required=True, type=int)
    parser.add_argument("--prompt", required=True)
    return parser.parse_args(argv)


def render_pages(source, pages, dpi):
    """Yields `(page, width, height, image)` for the requested range.

    Pages are counted from 1 and measured in PDF points, so the Rust side gets
    the page size the document format records instead of an image size.
    """
    import pypdfium2

    first, last = pages
    document = pypdfium2.PdfDocument(source)
    try:
        count = len(document)
        if last > count:
            sys.exit(f"page {last} was requested but {source} has {count} page(s)")
        scale = dpi / 72.0
        for number in range(first, last + 1):
            page = document[number - 1]
            width, height = page.get_size()
            image = page.render(scale=scale).to_pil().convert("RGB")
            yield number, float(width), float(height), image
    finally:
        document.close()


def load(family, models):
    import torch
    import transformers

    if family not in FAMILIES:
        sys.exit(f"unknown model family `{family}`")
    processor = transformers.AutoProcessor.from_pretrained(models, local_files_only=True)
    model_class = getattr(transformers, FAMILIES[family], None)
    if model_class is None:
        sys.exit(
            f"the pinned transformers {transformers.__version__} has no {FAMILIES[family]}"
        )
    # float32 on every device: bfloat16 kernels are not available in every CPU
    # build, and a silently cast page reads differently on each machine.
    model = model_class.from_pretrained(
        models, dtype=torch.float32, local_files_only=True
    )
    model.eval()
    return torch, processor, model


def read_page(torch, processor, model, image, prompt, max_tokens):
    messages = [
        {
            "role": "user",
            "content": [
                {"type": "image", "image": image},
                {"type": "text", "text": prompt},
            ],
        }
    ]
    inputs = processor.apply_chat_template(
        messages,
        tokenize=True,
        add_generation_prompt=True,
        return_dict=True,
        return_tensors="pt",
    )
    prompt_length = inputs["input_ids"].shape[1]
    with torch.inference_mode():
        # greedy decoding with the KV cache: PaddleOCR-VL's config sets
        # `use_cache: false`, and without the cache a page of this model costs an
        # hour instead of minutes.
        generated = model.generate(
            **inputs,
            max_new_tokens=max_tokens,
            do_sample=False,
            use_cache=True,
        )
    text = processor.batch_decode(
        generated[:, prompt_length:], skip_special_tokens=True
    )[0]
    return text.strip()


def main(argv):
    arguments = parse_arguments(argv)
    refuse_cloud_environment()
    torch, processor, model = load(arguments.family, arguments.models)
    pages = []
    for number, width, height, image in render_pages(
        arguments.source, arguments.pages, arguments.dpi
    ):
        text = read_page(
            torch, processor, model, image, arguments.prompt, arguments.max_tokens
        )
        pages.append(
            {
                "page": number,
                "width": width,
                "height": height,
                "text": text,
            }
        )
    report = {
        "format": REPORT_FORMAT,
        "family": arguments.family,
        "dpi": arguments.dpi,
        "max_tokens": arguments.max_tokens,
        "pages": pages,
    }
    with open(arguments.output, "w", encoding="utf-8") as handle:
        json.dump(report, handle, ensure_ascii=False)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
