"""Write the completions of one shard (RFC-0003), or score those of another worker
(RFC-0006).

Reads one JSON request from the first line of stdin and writes one JSON object
per completion to stdout, in the order of the prompts. hearthd keeps stdin open
until it has what it needs, so a closed stdin means that hearthd is gone.

Everything about text is decided here, because runtimes that turn the same
question into different tokens would find each other's honest work suspicious.
Each runtime adds a module `backend`, which only runs the model.
"""

import json
import os
import random
import sys
import threading
from datetime import datetime
from functools import partial
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))  # `python -I` leaves it out.

from transformers import AutoTokenizer
from transformers.utils import chat_template_utils

# What all backends are known to compute alike (RFC-0007 §5). They read some other
# models differently, and would then take honest text for foreign.
MODEL_TYPES = {"llama", "qwen2", "qwen3"}
ROPE_TYPES = {"default", "llama3"}
# Tokens that a model reads at once when it scores. Fewer leave the GPU idle, and with
# more of them, products of large matrices in float32 become slower.
AT_ONCE = 1024


class FixedClock(datetime):
    """Chat templates that print today's date must not depend on the day."""

    @classmethod
    def now(cls, tz=None):
        return cls(2026, 1, 1, tzinfo=tz)


def exit_with_parent():
    while os.read(0, 4096):
        pass
    os._exit(1)


def encode(tokenizer, prompt):
    if not tokenizer.chat_template:
        return tokenizer.encode(prompt)
    message = {"role": "user", "content": prompt}
    return tokenizer.apply_chat_template(
        [message], add_generation_prompt=True, return_dict=False
    )


def prompts_of(tokenizer, request, places):
    """What the model reads before it writes each of these completions."""
    items = [place // request["rollouts_per_prompt"] for place in places]
    encoded = {item: encode(tokenizer, request["prompts"][item]) for item in set(items)}
    return [encoded[item] for item in items]


def decode(tokenizer, tokens):
    return tokenizer.decode(tokens, clean_up_tokenization_spaces=False)


def split(tokenizer, text):
    """The usual tokens for a text. A model may write the same text with others."""
    return tokenizer.encode(text, add_special_tokens=False)


def numbers(seed, place):
    """The random numbers that choose the tokens of one completion in a shard, one after
    the other. They are more than 0 and at most 1. All of them are multiples of 2^-24, so
    they are the same in `float32`."""
    rng = random.Random(f"{seed} {place}")  # Hashed, unlike an integer.
    while True:
        yield (int(rng.random() * 2**24) + 1) / 2**24


def stop_tokens(tokenizer, path):
    """The tokens that end a text. The generation settings of a model take
    precedence over its configuration."""
    found = None
    for name in ("generation_config.json", "config.json"):
        if not found and (path / name).exists():
            found = json.loads((path / name).read_text("utf-8")).get("eos_token_id")
    found = [found] if isinstance(found, int) else found or []
    return sorted({*found, tokenizer.eos_token_id} - {None})


def check_design(path):
    config = json.loads((path / "config.json").read_text("utf-8"))
    rope = config.get("rope_parameters") or config.get("rope_scaling") or {}
    rope_type = rope.get("rope_type") or rope.get("type") or "default"
    model_type = config.get("model_type")
    if model_type not in MODEL_TYPES or rope_type not in ROPE_TYPES:
        sys.exit(f"cannot score text of a {model_type} model with {rope_type} positions")


def generate(model, tokenizer, prompts, request):
    limit = request["max_tokens"]
    numbers_of = partial(numbers, request["seed"])
    texts = model.generate(prompts, limit, request["temperature"], numbers_of)
    for tokens in texts:
        finish_reason = "length" if len(tokens) >= limit else "stop"
        completion = {"text": decode(tokenizer, tokens), "finish_reason": finish_reason}
        if split(tokenizer, completion["text"]) != tokens:
            completion["tokens"] = tokens
        yield completion


def batches(texts):
    """Put texts together for the model to read at once. Each takes as much room as the
    longest one with it, and those that do not fit together with another stay alone."""
    batch = []
    for text in sorted(texts, key=lambda text: len(text[1]) + len(text[2])):
        _, prompt, tokens = text
        if batch and (len(batch) + 1) * (len(prompt) + len(tokens)) > AT_ONCE:
            yield batch
            batch = []
        batch.append(text)
    if batch:
        yield batch


def score(model, tokenizer, prompts, request):
    """Report how likely each text is, or None if the model cannot have written it.
    Every text needs an answer in reasonable time. Otherwise a worker could avoid an
    audit by handing in something that nobody can score."""
    limit, places = request["max_tokens"], request["places"]
    longest = limit * max(map(len, tokenizer.get_vocab()))
    vocabulary = model.vocabulary()

    def written(completion):
        """The tokens of a text, with one that ended it. None if it is impossible."""
        text, tokens = completion["text"], completion.get("tokens")
        stopped = completion["finish_reason"] == "stop"
        # Splitting a huge text into tokens could outlast the lease.
        if len(text) > longest or (stopped and not model.stops):
            return None
        if tokens is None:
            tokens = split(tokenizer, text)
        # The limit ends a text when it is reached, and not before or after.
        fits_limit = len(tokens) < limit if stopped else len(tokens) == limit
        if (
            not fits_limit
            or max(tokens, default=0) >= vocabulary
            or not set(tokens).isdisjoint(model.stops)
            or decode(tokenizer, tokens) != text
        ):
            return None
        # Which of several tokens ended the text is unknown, so one stands for all.
        return tokens + model.stops[:1] * stopped

    found = zip(prompts, map(written, request["completions"]), strict=True)
    texts = [(n, prompt, tokens) for n, (prompt, tokens) in enumerate(found) if tokens is not None]
    reports = [None] * len(places)
    for batch in batches(texts):
        found = model.compare([text[1:] for text in batch], request["temperature"])
        for (n, *_), (*shares, hotter, colder) in zip(batch, found, strict=True):
            chosen = zip(numbers(request["seed"], places[n]), *shares)
            chosen = [[float(f"{one:.8g}") for one in token] for token in chosen]
            reports[n] = {"chosen": chosen, "hotter": hotter, "colder": colder}
    return reports


def main():
    # Libraries print to stdout as they please. Only results may arrive there.
    results = os.fdopen(os.dup(1), "w", encoding="utf-8")
    os.dup2(2, 1)
    request = json.loads(sys.stdin.buffer.readline())
    threading.Thread(target=exit_with_parent, daemon=True).start()
    chat_template_utils.datetime = FixedClock

    path = Path(request["model"])
    scoring = "completions" in request
    if scoring:
        check_design(path)
    tokenizer = AutoTokenizer.from_pretrained(path, trust_remote_code=False)
    everything = range(len(request["prompts"]) * request["rollouts_per_prompt"])
    prompts = prompts_of(tokenizer, request, request["places"] if scoring else everything)

    from backend import Generator, Scorer  # Slow, and it may print something.

    stops = stop_tokens(tokenizer, path)
    model = (Scorer if scoring else Generator)(path, stops, request["memory_bytes"])
    for result in (score if scoring else generate)(model, tokenizer, prompts, request):
        line = json.dumps(result, ensure_ascii=False, separators=(",", ":"))
        print(line, file=results, flush=True)


if __name__ == "__main__":
    main()
